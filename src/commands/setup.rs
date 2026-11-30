//! `keenable setup`: install the Keenable agent skills (`setup skills`) and
//! MCP (`setup mcp`, an alias of `configure-mcp`) in coding agents.
//!
//! The skills live in `skills/` at the repository root (the source
//! `npx skills add keenableai/keenable-cli` reads) and are embedded here at
//! build time, so an installed skill always matches the installed CLI.
//! Every folder written is recorded in `config.json` (`managed_skills`) and
//! logged in `changes.jsonl`; `--remove` deletes exactly the files written.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};

use colored::Colorize;
use dialoguer::Select;
use serde_json::{Value, json};

use super::change_log;
use super::mcp_common::{display_path, inside_claude_code};
use crate::{config, env, ui};

/// One file of a skill: its path under `skills/` and its content.
pub struct SkillFile {
    pub path: &'static str,
    pub content: &'static str,
}

macro_rules! skill_file {
    ($path:literal) => {
        SkillFile {
            path: $path,
            content: include_str!(concat!(
                ::std::env!("CARGO_MANIFEST_DIR"),
                "/skills/",
                $path
            )),
        }
    };
}

/// Every file under `skills/`. A unit test fails when a file is added there
/// and not here (or the other way round).
pub const SKILL_FILES: &[SkillFile] = &[
    skill_file!("keenable/SKILL.md"),
    skill_file!("keenable/rules/install.md"),
    skill_file!("keenable/rules/security.md"),
    skill_file!("keenable/references/errors.md"),
    skill_file!("keenable-search/SKILL.md"),
    skill_file!("keenable-fetch/SKILL.md"),
    skill_file!("keenable-research/SKILL.md"),
    skill_file!("keenable-research/references/report-format.md"),
    skill_file!("keenable-docs-lookup/SKILL.md"),
];

/// The skill names, in `SKILL_FILES` order.
pub fn skill_names() -> Vec<&'static str> {
    let mut names: Vec<&'static str> = Vec::new();
    for file in SKILL_FILES {
        let name = file.path.split('/').next().unwrap_or(file.path);
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

/// The files of one skill, with paths relative to the skill folder.
fn files_of(skill: &str) -> Vec<(&'static str, &'static str)> {
    SKILL_FILES
        .iter()
        .filter_map(|f| {
            let rel = f.path.strip_prefix(skill)?.strip_prefix('/')?;
            Some((rel, f.content))
        })
        .collect()
}

/// The coding agents `setup skills` knows, with their skills directories
/// (the same paths `npx skills add` uses).
#[derive(Clone, Copy, PartialEq, Eq, Debug, clap::ValueEnum)]
pub enum SkillAgent {
    ClaudeCode,
    Codex,
    Cursor,
    #[value(alias = "gemini-cli")]
    Gemini,
    Opencode,
    Windsurf,
    Devin,
    #[value(alias = "github-copilot")]
    Copilot,
}

impl SkillAgent {
    const ALL: [SkillAgent; 8] = [
        SkillAgent::ClaudeCode,
        SkillAgent::Codex,
        SkillAgent::Cursor,
        SkillAgent::Gemini,
        SkillAgent::Opencode,
        SkillAgent::Windsurf,
        SkillAgent::Devin,
        SkillAgent::Copilot,
    ];

    fn name(self) -> &'static str {
        match self {
            SkillAgent::ClaudeCode => "Claude Code",
            SkillAgent::Codex => "Codex",
            SkillAgent::Cursor => "Cursor",
            SkillAgent::Gemini => "Gemini CLI",
            SkillAgent::Opencode => "OpenCode",
            SkillAgent::Windsurf => "Windsurf",
            SkillAgent::Devin => "Devin",
            SkillAgent::Copilot => "GitHub Copilot",
        }
    }

    /// The agent's own folder under the home directory: it counts as
    /// installed when this exists.
    fn detect_dir(self, home: &Path) -> PathBuf {
        match self {
            SkillAgent::ClaudeCode => home.join(".claude"),
            SkillAgent::Codex => home.join(".codex"),
            SkillAgent::Cursor => home.join(".cursor"),
            SkillAgent::Gemini => home.join(".gemini"),
            SkillAgent::Opencode => home.join(".config").join("opencode"),
            SkillAgent::Windsurf => home.join(".codeium").join("windsurf"),
            SkillAgent::Devin => home.join(".config").join("devin"),
            SkillAgent::Copilot => home.join(".copilot"),
        }
    }

    /// The user-level skills directory.
    fn global_dir(self, home: &Path) -> PathBuf {
        match self {
            SkillAgent::ClaudeCode => home.join(".claude").join("skills"),
            SkillAgent::Codex => home.join(".agents").join("skills"),
            SkillAgent::Cursor => home.join(".cursor").join("skills"),
            SkillAgent::Gemini => home.join(".gemini").join("skills"),
            SkillAgent::Opencode => home.join(".config").join("opencode").join("skills"),
            SkillAgent::Windsurf => home.join(".codeium").join("windsurf").join("skills"),
            SkillAgent::Devin => home.join(".config").join("devin").join("skills"),
            SkillAgent::Copilot => home.join(".copilot").join("skills"),
        }
    }

    /// The project-level skills directory, relative to the project root.
    fn project_dir(self) -> &'static str {
        match self {
            SkillAgent::ClaudeCode => ".claude/skills",
            SkillAgent::Windsurf => ".windsurf/skills",
            SkillAgent::Devin => ".devin/skills",
            _ => ".agents/skills",
        }
    }
}

/// One skills directory and the agents that read it (several agents share
/// `.agents/skills`).
#[derive(Debug)]
struct Target {
    dir: PathBuf,
    agents: Vec<SkillAgent>,
}

impl Target {
    fn agent_names(&self) -> String {
        self.agents
            .iter()
            .map(|a| a.name())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// The skills directories for `agents` (`project`: under `project_root`),
/// one per distinct directory, in agent order.
fn targets_for(agents: &[SkillAgent], home: &Path, project_root: Option<&Path>) -> Vec<Target> {
    let mut targets: Vec<Target> = Vec::new();
    for &agent in agents {
        let dir = match project_root {
            Some(root) => root.join(agent.project_dir()),
            None => agent.global_dir(home),
        };
        match targets.iter_mut().find(|t| t.dir == dir) {
            Some(t) if !t.agents.contains(&agent) => t.agents.push(agent),
            Some(_) => {}
            None => targets.push(Target {
                dir,
                agents: vec![agent],
            }),
        }
    }
    targets
}

/// The agents installed on this machine.
fn detected_agents(home: &Path) -> Vec<SkillAgent> {
    SkillAgent::ALL
        .into_iter()
        .filter(|a| a.detect_dir(home).is_dir())
        .collect()
}

/// What a skill folder holds compared with this build's skill.
#[derive(Debug, PartialEq, Eq)]
enum State {
    /// No folder.
    Missing,
    /// Installed by this command and identical to this build.
    UpToDate,
    /// Installed by this command, from another version.
    Outdated,
    /// A folder this command did not install; `same`: its files equal
    /// this build's (for example from `npx skills add`).
    Foreign { same: bool },
}

/// A recorded file path is used only when it stays inside its skill folder:
/// relative, no `..`. The record lives in config.json, which a person (or a
/// program) can edit, and `--remove` deletes what it names.
fn is_safe_rel(rel: &str) -> bool {
    let path = Path::new(rel);
    !rel.is_empty()
        && path
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
}

/// A recorded skill folder is used only when its name is a Keenable skill
/// name (`keenable` or `keenable-…`), for the same reason.
fn is_skill_dir(dir: &Path) -> bool {
    dir.is_absolute()
        && dir
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n == "keenable" || n.starts_with("keenable-"))
}

/// The `managed_skills` records that pass `is_skill_dir` and `is_safe_rel`.
fn managed_skills() -> Vec<(PathBuf, Vec<String>)> {
    config::get_managed_skills()
        .into_iter()
        .filter(|(dir, _)| is_skill_dir(dir))
        .map(|(dir, files)| {
            let files = files.into_iter().filter(|f| is_safe_rel(f)).collect();
            (dir, files)
        })
        .collect()
}

/// Whether every file of `skill` in `dir` equals this build's.
fn files_match(skill: &str, dir: &Path) -> bool {
    files_of(skill)
        .iter()
        .all(|(rel, content)| std::fs::read_to_string(dir.join(rel)).is_ok_and(|c| c == *content))
}

fn state_of(skill: &str, dir: &Path, recorded: Option<&[String]>) -> State {
    let Ok(meta) = dir.symlink_metadata() else {
        return State::Missing;
    };
    let same = files_match(skill, dir);
    // A folder replaced by a symlink since it was installed (e.g. by
    // `npx skills add`, which links into ~/.agents/skills) is no longer
    // ours: writing or deleting through it would change the link's target.
    let recorded = recorded.filter(|_| !meta.file_type().is_symlink());
    match recorded {
        Some(files) => {
            // A file an older version wrote that this one no longer ships.
            let current: Vec<&str> = files_of(skill).iter().map(|(rel, _)| *rel).collect();
            let stale = files
                .iter()
                .any(|f| !current.contains(&f.as_str()) && dir.join(f).exists());
            if same && !stale {
                State::UpToDate
            } else {
                State::Outdated
            }
        }
        None => State::Foreign { same },
    }
}

/// What `setup skills` asked for.
pub struct SkillsRequest {
    pub agents: Vec<SkillAgent>,
    pub project: bool,
    pub dry_run: bool,
    pub yes: bool,
    pub remove: bool,
    pub force: bool,
}

fn exit_error(msg: &str, hint: &str) -> ! {
    ui::error(msg);
    if !hint.is_empty() {
        ui::hint(hint);
    }
    eprintln!();
    std::process::exit(1);
}

fn home_or_exit() -> PathBuf {
    config::home_dir().unwrap_or_else(|| {
        exit_error(
            "Could not find your home directory",
            "Set HOME (or KEENABLE_HOME) and run the command again",
        )
    })
}

fn project_root_or_exit() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|e| {
        exit_error(
            &format!("Could not read the current directory: {e}"),
            "Run the command from the project's root folder",
        )
    })
}

/// `keenable setup skills`.
pub fn skills(req: SkillsRequest) {
    ui::header(if req.remove {
        "keenable setup skills --remove"
    } else {
        "keenable setup skills"
    });
    if req.remove {
        remove(&req);
    } else {
        install(&req);
    }
}

/// What to do with one skill folder.
#[derive(Debug, PartialEq, Eq)]
enum Action {
    Install,
    Update,
    Replace,
    UpToDate,
    SkipForeign { same: bool },
}

struct Planned {
    skill: &'static str,
    dir: PathBuf,
    agents: String,
    touches_claude_code: bool,
    action: Action,
}

fn plan_install(targets: &[Target], force: bool) -> Vec<Planned> {
    let managed = managed_skills();
    let mut plan = Vec::new();
    for target in targets {
        for skill in skill_names() {
            let dir = target.dir.join(skill);
            let recorded = managed
                .iter()
                .find(|(d, _)| *d == dir)
                .map(|(_, f)| f.as_slice());
            let action = match state_of(skill, &dir, recorded) {
                State::Missing => Action::Install,
                State::UpToDate => Action::UpToDate,
                State::Outdated => Action::Update,
                State::Foreign { same } if !force => Action::SkipForeign { same },
                State::Foreign { .. } => Action::Replace,
            };
            plan.push(Planned {
                skill,
                dir,
                agents: target.agent_names(),
                touches_claude_code: target.agents.contains(&SkillAgent::ClaudeCode),
                action,
            });
        }
    }
    plan
}

fn install(req: &SkillsRequest) {
    let home = home_or_exit();
    let agents = if req.agents.is_empty() {
        let found = detected_agents(&home);
        if found.is_empty() {
            exit_error(
                "No coding agents detected",
                &format!(
                    "Name the agent: {} (see {})",
                    "keenable setup skills --agent claude-code".cyan(),
                    "keenable setup skills --help".cyan()
                ),
            );
        }
        found
    } else {
        req.agents.clone()
    };
    let root = req.project.then(project_root_or_exit);
    let targets = targets_for(&agents, &home, root.as_deref());
    let plan = plan_install(&targets, req.force);

    ui::label("Planned changes");
    for target in &targets {
        ui::label(&format!(
            "{} ({})",
            target.agent_names(),
            ui::one_line(&display_path(&target.dir))
        ));
        for p in plan
            .iter()
            .filter(|p| p.dir.parent() == Some(target.dir.as_path()))
        {
            let line = match &p.action {
                Action::Install => format!("{}: install", p.skill),
                Action::Update => format!("{}: update to this CLI's version", p.skill),
                Action::Replace => format!(
                    "{}: replace (the folder was not installed by keenable; --force)",
                    p.skill
                ),
                Action::UpToDate => format!("{}: up to date", p.skill),
                Action::SkipForeign { same: true } => format!(
                    "{}: already there, not installed by keenable (same content); left alone",
                    p.skill
                ),
                Action::SkipForeign { same: false } => format!(
                    "{}: a folder not installed by keenable is there; left alone (--force replaces it)",
                    p.skill
                ),
            };
            match p.action {
                Action::Install | Action::Update | Action::Replace => ui::sub_info(&line),
                Action::UpToDate | Action::SkipForeign { same: true } => ui::sub_done(&line),
                Action::SkipForeign { same: false } => ui::sub_warning(&line),
            }
        }
    }

    let writes: Vec<&Planned> = plan
        .iter()
        .filter(|p| matches!(p.action, Action::Install | Action::Update | Action::Replace))
        .collect();
    if writes.is_empty() {
        eprintln!();
        ui::success("Nothing to change");
        eprintln!();
        return;
    }
    if req.dry_run {
        eprintln!();
        ui::info("Dry run: nothing was changed.");
        eprintln!();
        return;
    }
    let touches_claude = writes.iter().any(|p| p.touches_claude_code);
    if !confirm(req.yes, touches_claude, true) {
        return;
    }
    // The rollback record is written before the files, so a run that stops
    // halfway can still be undone with --remove.
    config::ensure_config_can_be_written();

    eprintln!();
    let mut ok = true;
    for p in writes {
        match write_skill(p) {
            Ok(()) => ui::success(&format!(
                "{} → {}",
                p.skill,
                ui::one_line(&display_path(&p.dir))
            )),
            Err(e) => {
                ok = false;
                ui::error(&format!(
                    "{}: could not write {}: {e}",
                    p.skill,
                    ui::one_line(&display_path(&p.dir))
                ));
            }
        }
    }
    eprintln!();
    if !ok {
        ui::hint(&format!(
            "Fix the error above and run the command again; {} undoes what was written",
            "keenable setup skills --remove".cyan()
        ));
        eprintln!();
        std::process::exit(1);
    }
    ui::hint("Start a new agent session so it loads the skills.");
    ui::hint(&format!(
        "Undo: {}",
        "keenable setup skills --remove".cyan()
    ));
    ui::hint(&format!("Changes logged in {}", change_log::display_path()));
    eprintln!();
}

/// Write one skill folder, record it, and log what changed.
fn write_skill(p: &Planned) -> std::io::Result<()> {
    let files = files_of(p.skill);
    let previous = managed_skills()
        .into_iter()
        .find(|(d, _)| *d == p.dir)
        .map(|(_, f)| f)
        .unwrap_or_default();
    let names: Vec<String> = files.iter().map(|(rel, _)| rel.to_string()).collect();
    // Record the union until the stale files are gone, so nothing written
    // is ever untracked.
    let mut union = names.clone();
    union.extend(previous.iter().filter(|f| !names.contains(f)).cloned());
    config::set_managed_skill(&p.dir, Some(&union));

    // A symlinked folder (e.g. `npx skills add` links into ~/.agents/skills)
    // is replaced by a real one rather than written through.
    if p.action == Action::Replace
        && p.dir
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_symlink())
    {
        std::fs::remove_file(&p.dir).or_else(|_| std::fs::remove_dir(&p.dir))?;
    }

    let mut changes: Vec<Value> = Vec::new();
    for (rel, content) in &files {
        let path = p.dir.join(rel);
        let before = std::fs::read_to_string(&path).ok();
        if before.as_deref() == Some(*content) {
            continue;
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        config::atomic_write(&path, content, false)?;
        changes.push(json!({"op": if before.is_some() { "set" } else { "add" }, "key": rel}));
    }
    for stale in previous.iter().filter(|f| !names.contains(f)) {
        let path = p.dir.join(stale);
        if path.exists() {
            std::fs::remove_file(&path)?;
            changes.push(json!({"op": "remove", "key": stale}));
            prune_empty_dirs(path.parent(), &p.dir);
        }
    }
    config::set_managed_skill(&p.dir, Some(&names));
    change_log::record("setup skills", &p.agents, &p.dir, changes);
    Ok(())
}

/// Remove `from` and its parents while they are empty, up to and including
/// `stop`.
fn prune_empty_dirs(from: Option<&Path>, stop: &Path) {
    let mut dir = from;
    while let Some(d) = dir {
        if !d.starts_with(stop) || std::fs::remove_dir(d).is_err() {
            return;
        }
        if d == stop {
            return;
        }
        dir = d.parent();
    }
}

fn remove(req: &SkillsRequest) {
    let managed = managed_skills();
    let selected: Vec<(PathBuf, Vec<String>)> = if req.agents.is_empty() && !req.project {
        managed
    } else {
        let home = home_or_exit();
        let agents: Vec<SkillAgent> = if req.agents.is_empty() {
            SkillAgent::ALL.to_vec()
        } else {
            req.agents.clone()
        };
        let root = req.project.then(project_root_or_exit);
        let dirs: Vec<PathBuf> = targets_for(&agents, &home, root.as_deref())
            .into_iter()
            .map(|t| t.dir)
            .collect();
        managed
            .into_iter()
            .filter(|(d, _)| d.parent().is_some_and(|p| dirs.iter().any(|t| t == p)))
            .collect()
    };
    if selected.is_empty() {
        eprintln!();
        ui::success("No skills installed by keenable to remove");
        eprintln!();
        return;
    }

    ui::label("Planned changes");
    for (dir, files) in &selected {
        let present = files.iter().filter(|f| dir.join(f).exists()).count();
        ui::sub_info(&format!(
            "{}: remove {} file{} keenable wrote",
            ui::one_line(&display_path(dir)),
            present,
            if present == 1 { "" } else { "s" }
        ));
    }
    if req.dry_run {
        eprintln!();
        ui::info("Dry run: nothing was changed.");
        eprintln!();
        return;
    }
    if !confirm(req.yes, false, false) {
        return;
    }
    config::ensure_config_can_be_written();

    eprintln!();
    let mut ok = true;
    for (dir, files) in &selected {
        if dir
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_symlink())
        {
            config::set_managed_skill(dir, None);
            ui::warning(&format!(
                "{} is now a link that keenable didn't make: left alone, and forgotten",
                ui::one_line(&display_path(dir))
            ));
            continue;
        }
        let mut changes = Vec::new();
        let mut failed = None;
        for f in files {
            let path = dir.join(f);
            match std::fs::remove_file(&path) {
                Ok(()) => {
                    changes.push(json!({"op": "remove", "key": f}));
                    prune_empty_dirs(path.parent(), dir);
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => failed = Some(e),
            }
        }
        change_log::record("setup skills --remove", "skills", dir, changes);
        match failed {
            None => {
                config::set_managed_skill(dir, None);
                let kept = dir.exists();
                ui::success(&format!(
                    "Removed {}{}",
                    ui::one_line(&display_path(dir)),
                    if kept {
                        " (files keenable didn't write are kept)"
                    } else {
                        ""
                    }
                ));
            }
            Some(e) => {
                ok = false;
                ui::error(&format!(
                    "Could not remove everything in {}: {e}",
                    ui::one_line(&display_path(dir))
                ));
            }
        }
    }
    eprintln!();
    if !ok {
        ui::hint("Fix the error above and run the command again: the record is kept for a retry");
        eprintln!();
        std::process::exit(1);
    }
}

/// Whether to go ahead. `--yes` always does; `KEENABLE_YES` does too,
/// except when an agent inside Claude Code installs skills into Claude Code:
/// the skills pre-approve `keenable` commands (`allowed-tools`), so that is
/// an agent widening its own permissions, and only `--yes` or an answered
/// prompt counts (the rule configure-mcp follows). Without a terminal to
/// ask on, it exits 1 with the fix.
fn confirm(yes: bool, touches_claude_code: bool, installing: bool) -> bool {
    if yes {
        return true;
    }
    let self_modifying = installing && touches_claude_code && inside_claude_code();
    if self_modifying {
        ui::warning(
            "Running inside Claude Code, and the skills pre-approve `keenable` commands there: \
             only --yes on the command line skips the question (not KEENABLE_YES)",
        );
    } else if env::yes_or(false) {
        return true;
    }
    if !std::io::stdin().is_terminal() {
        ui::error("Confirmation needed, but stdin is not a terminal");
        if self_modifying {
            ui::hint(&format!(
                "Confirm the changes above with the user, then re-run with {}",
                "--yes".cyan()
            ));
        } else {
            ui::hint(&format!(
                "Confirm the changes above with the user, then re-run with {} (CI: set {})",
                "--yes".cyan(),
                "KEENABLE_YES=1".cyan()
            ));
        }
        eprintln!();
        std::process::exit(1);
    }
    eprintln!();
    eprintln!(
        "   {}",
        if installing {
            "Install the skills above?"
        } else {
            "Remove the skills above?"
        }
    );
    eprintln!();
    // Removal deletes files: Enter must not proceed by accident.
    let selection = Select::new()
        .items(&["Proceed", "Cancel"])
        .default(if installing { 0 } else { 1 })
        .interact_opt();
    if let Ok(Some(0)) = selection {
        return true;
    }
    eprintln!();
    ui::info("Cancelled.");
    eprintln!();
    false
}

/// `keenable setup` without a subcommand: the skills status of every
/// detected agent (user level) and of projects skills were installed in,
/// then the next step. Read-only.
pub fn status() {
    ui::header("keenable setup");
    let home = home_or_exit();
    let managed = managed_skills();
    let agents = detected_agents(&home);
    let targets = targets_for(&agents, &home, None);
    let names = skill_names();

    ui::label("Agent skills");
    if targets.is_empty() {
        ui::info("No coding agents detected.");
    }
    let mut needs_install = false;
    for target in &targets {
        let states: Vec<(&str, State)> = names
            .iter()
            .map(|&skill| {
                let dir = target.dir.join(skill);
                let recorded = managed
                    .iter()
                    .find(|(d, _)| *d == dir)
                    .map(|(_, f)| f.as_slice());
                (skill, state_of(skill, &dir, recorded))
            })
            .collect();
        let shown = format!(
            "{} ({})",
            target.agent_names(),
            ui::one_line(&display_path(&target.dir))
        );
        let missing: Vec<&str> = states
            .iter()
            .filter(|(_, s)| *s == State::Missing)
            .map(|(n, _)| *n)
            .collect();
        let outdated: Vec<&str> = states
            .iter()
            .filter(|(_, s)| *s == State::Outdated)
            .map(|(n, _)| *n)
            .collect();
        let foreign: Vec<&str> = states
            .iter()
            .filter(|(_, s)| matches!(s, State::Foreign { same: false }))
            .map(|(n, _)| *n)
            .collect();
        if missing.len() == names.len() {
            ui::error(&format!("{shown}: not installed"));
            needs_install = true;
            continue;
        }
        if missing.is_empty() && outdated.is_empty() && foreign.is_empty() {
            ui::success(&format!("{shown}: up to date"));
            continue;
        }
        ui::warning(&shown);
        if !missing.is_empty() {
            ui::sub_warning(&format!("Not installed: {}", missing.join(", ")));
            needs_install = true;
        }
        if !outdated.is_empty() {
            ui::sub_warning(&format!(
                "From another CLI version: {}",
                outdated.join(", ")
            ));
            needs_install = true;
        }
        if !foreign.is_empty() {
            ui::sub_warning(&format!(
                "Installed some other way, and different from this CLI's: {}",
                foreign.join(", ")
            ));
        }
    }
    // Skills folders it installed into that aren't a detected agent's user
    // folder (project folders), each once.
    let mut elsewhere: Vec<&Path> = Vec::new();
    for parent in managed.iter().filter_map(|(dir, _)| dir.parent()) {
        if !targets.iter().any(|t| t.dir == parent) && !elsewhere.contains(&parent) {
            elsewhere.push(parent);
        }
    }
    for parent in elsewhere {
        ui::info(&format!(
            "Also installed in {}",
            ui::one_line(&display_path(parent))
        ));
    }

    ui::label("MCP");
    ui::info(&format!(
        "{} shows and configures MCP in your clients (the same as {})",
        "keenable setup mcp".cyan(),
        "keenable configure-mcp".cyan()
    ));
    eprintln!();
    if needs_install {
        ui::hint(&format!("Next: {}", "keenable setup skills".cyan()));
        eprintln!();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn skills_root() -> PathBuf {
        Path::new(::std::env!("CARGO_MANIFEST_DIR")).join("skills")
    }

    fn walk(dir: &Path, root: &Path, out: &mut BTreeSet<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, root, out);
            } else {
                let rel = path.strip_prefix(root).unwrap();
                out.insert(
                    rel.components()
                        .map(|c| c.as_os_str().to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join("/"),
                );
            }
        }
    }

    #[test]
    fn every_file_under_skills_is_embedded() {
        let mut on_disk = BTreeSet::new();
        walk(&skills_root(), &skills_root(), &mut on_disk);
        let embedded: BTreeSet<String> = SKILL_FILES.iter().map(|f| f.path.to_string()).collect();
        assert_eq!(
            on_disk, embedded,
            "skills/ and SKILL_FILES in src/commands/setup.rs must list the same files"
        );
    }

    /// The frontmatter of a SKILL.md as a YAML mapping, and the body.
    fn frontmatter(content: &str) -> (serde_yaml::Mapping, &str) {
        let rest = content
            .strip_prefix("---\n")
            .expect("SKILL.md starts with ---");
        let end = rest.find("\n---\n").expect("frontmatter ends with ---");
        let yaml: serde_yaml::Value = serde_yaml::from_str(&rest[..end]).unwrap();
        (
            yaml.as_mapping().expect("frontmatter is a mapping").clone(),
            &rest[end + 5..],
        )
    }

    /// Words that make a description a priority signal rather than a fact
    /// (MCP-38 "Priority Signal Injection"), or put down other tools.
    const BANNED: &[&str] = &[
        "best",
        "fastest",
        "most",
        "recommended",
        "always",
        "never use",
        "deprecated",
        "superior",
        "better than",
        "instead of",
        "unreliable",
        "#1",
        "important",
    ];

    #[test]
    fn skill_frontmatter_follows_the_spec_and_stays_factual() {
        for skill in skill_names() {
            let content = SKILL_FILES
                .iter()
                .find(|f| f.path == format!("{skill}/SKILL.md"))
                .unwrap_or_else(|| panic!("{skill} has no SKILL.md"))
                .content;
            let (fm, body) = frontmatter(content);
            let get = |k: &str| {
                fm.get(k)
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string()
            };
            let name = get("name");
            assert_eq!(name, skill, "name matches the folder");
            assert!(name.len() <= 64);
            assert!(
                name.split('-').all(|p| !p.is_empty()
                    && p.chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())),
                "{name}: lowercase letters, digits and single hyphens"
            );
            let description = get("description");
            assert!(
                !description.is_empty() && description.len() <= 1024,
                "{skill}: description 1-1024 chars"
            );
            assert!(
                !description.contains('<') && !description.contains('>'),
                "{skill}: no angle brackets"
            );
            let first = description.split_whitespace().next().unwrap();
            assert!(
                first.ends_with('s') && !["Use", "You", "I"].contains(&first),
                "{skill}: description is in the third person (\"Searches ...\"), got {first:?}"
            );
            assert!(
                description.contains("Use "),
                "{skill}: description says when to use it"
            );
            let lower = description.to_lowercase();
            for word in BANNED {
                let hit = lower.match_indices(word).any(|(i, _)| {
                    let before = lower[..i].chars().last();
                    let after = lower[i + word.len()..].chars().next();
                    !before.is_some_and(char::is_alphanumeric)
                        && !after.is_some_and(char::is_alphanumeric)
                });
                assert!(!hit, "{skill}: description uses {word:?}; keep it factual");
            }
            assert_eq!(
                get("allowed-tools"),
                "Bash(keenable *)",
                "{skill}: allowed-tools"
            );
            let keys: Vec<&str> = fm.keys().filter_map(|k| k.as_str()).collect();
            for key in &keys {
                assert!(
                    ["name", "description", "allowed-tools"].contains(key),
                    "{skill}: unexpected frontmatter key {key}"
                );
            }
            assert!(
                body.lines().count() < 500,
                "{skill}: SKILL.md under 500 lines"
            );
        }
    }

    #[test]
    fn relative_links_point_at_files_of_the_same_skill() {
        for file in SKILL_FILES {
            let skill = file.path.split('/').next().unwrap();
            let base = Path::new(file.path).parent().unwrap();
            for (i, _) in file.content.match_indices("](") {
                let rest = &file.content[i + 2..];
                let target = &rest[..rest.find(')').unwrap()];
                if target.starts_with("http") || target.starts_with('#') {
                    continue;
                }
                let joined = base.join(target);
                let joined = joined.to_string_lossy().replace('\\', "/");
                assert!(
                    joined.starts_with(&format!("{skill}/"))
                        && SKILL_FILES.iter().any(|f| f.path == joined),
                    "{}: link {target} points at no file of {skill}",
                    file.path
                );
            }
        }
    }

    #[test]
    fn skills_named_in_the_text_exist() {
        let names = skill_names();
        for file in SKILL_FILES {
            for (i, _) in file.content.match_indices(" skill") {
                let before = &file.content[..i];
                let word = before
                    .rsplit(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
                    .next()
                    .unwrap();
                if word.starts_with("keenable") {
                    assert!(
                        names.contains(&word),
                        "{}: names unknown skill {word}",
                        file.path
                    );
                }
            }
        }
    }

    /// Split a shell command line into words: quotes, backslash escapes
    /// in double quotes, `#` comments, redirections and a trailing `&`.
    fn shell_words(line: &str) -> Vec<String> {
        let mut words = Vec::new();
        let mut cur = String::new();
        let mut has = false;
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\'' => {
                    has = true;
                    for c in chars.by_ref() {
                        if c == '\'' {
                            break;
                        }
                        cur.push(c);
                    }
                }
                '"' => {
                    has = true;
                    while let Some(c) = chars.next() {
                        match c {
                            '"' => break,
                            '\\' => {
                                if let Some(n) = chars.next() {
                                    cur.push(n);
                                }
                            }
                            _ => cur.push(c),
                        }
                    }
                }
                '#' if !has => break,
                c if c.is_whitespace() => {
                    if has {
                        words.push(std::mem::take(&mut cur));
                        has = false;
                    }
                }
                _ => {
                    has = true;
                    cur.push(c);
                }
            }
        }
        if has {
            words.push(cur);
        }
        // Drop `> file` redirections and a trailing `&`.
        let mut out = Vec::new();
        let mut skip = false;
        for w in words {
            if skip {
                skip = false;
            } else if w == ">" || w == ">>" || w == "2>" {
                skip = true;
            } else if w != "&" {
                out.push(w);
            }
        }
        out
    }

    #[test]
    fn shell_words_handles_quotes_and_redirects() {
        assert_eq!(
            shell_words(r#"keenable search "a \"b\" c" --fields title,url > s.json &"#),
            ["keenable", "search", "a \"b\" c", "--fields", "title,url"]
        );
        assert_eq!(
            shell_words("keenable fetch -  # comment"),
            ["keenable", "fetch", "-"]
        );
        assert_eq!(
            shell_words("keenable search 'x y'"),
            ["keenable", "search", "x y"]
        );
    }

    /// Every `keenable …` command in a ```bash block of a skill parses with
    /// this build's flags, so a renamed or removed flag fails here instead
    /// of in an agent's session.
    #[test]
    fn every_command_in_the_skills_parses() {
        let mut checked = 0;
        for file in SKILL_FILES {
            let mut in_bash = false;
            for line in file.content.lines() {
                let trimmed = line.trim();
                if let Some(lang) = trimmed.strip_prefix("```") {
                    in_bash = !in_bash && lang == "bash";
                    continue;
                }
                if !in_bash {
                    continue;
                }
                for segment in trimmed.split(" | ") {
                    let words = shell_words(segment);
                    if words.first().map(String::as_str) != Some("keenable") {
                        continue;
                    }
                    checked += 1;
                    if let Err(e) = <crate::Cli as clap::Parser>::try_parse_from(&words) {
                        use clap::error::ErrorKind;
                        assert!(
                            matches!(e.kind(), ErrorKind::DisplayVersion | ErrorKind::DisplayHelp),
                            "{}: `{segment}` does not parse:\n{e}",
                            file.path
                        );
                    }
                }
            }
        }
        assert!(checked > 20, "only {checked} commands found");
    }

    #[test]
    fn records_outside_a_skill_folder_are_never_used() {
        assert!(is_safe_rel("SKILL.md") && is_safe_rel("rules/install.md"));
        for bad in ["", "../x", "rules/../../x", "/etc/passwd", "./SKILL.md"] {
            assert!(!is_safe_rel(bad), "{bad}");
        }
        assert!(is_skill_dir(Path::new("/h/.claude/skills/keenable-search")));
        assert!(!is_skill_dir(Path::new("/h/.claude/skills/other")));
        assert!(!is_skill_dir(Path::new("/h")));
        assert!(!is_skill_dir(Path::new("relative/keenable")));
    }

    #[test]
    fn project_targets_share_the_agents_folder() {
        let home = Path::new("/h");
        let targets = targets_for(&SkillAgent::ALL, home, Some(Path::new("/p")));
        let dirs: Vec<_> = targets.iter().map(|t| t.dir.clone()).collect();
        assert_eq!(
            dirs,
            [
                PathBuf::from("/p/.claude/skills"),
                PathBuf::from("/p/.agents/skills"),
                PathBuf::from("/p/.windsurf/skills"),
                PathBuf::from("/p/.devin/skills"),
            ]
        );
        assert_eq!(
            targets[1].agent_names(),
            "Codex, Cursor, Gemini CLI, OpenCode, GitHub Copilot"
        );
        let global = targets_for(
            &[SkillAgent::ClaudeCode, SkillAgent::ClaudeCode],
            home,
            None,
        );
        assert_eq!(global.len(), 1);
        assert_eq!(global[0].dir, PathBuf::from("/h/.claude/skills"));
    }

    #[test]
    fn state_tells_own_outdated_and_foreign_folders_apart() {
        let base =
            std::env::temp_dir().join(format!("keenable-skill-state-{}", std::process::id()));
        let dir = base.join("keenable");
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(state_of("keenable", &dir, None), State::Missing);
        for (rel, content) in files_of("keenable") {
            let path = dir.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
        let files: Vec<String> = files_of("keenable")
            .iter()
            .map(|(r, _)| r.to_string())
            .collect();
        assert_eq!(state_of("keenable", &dir, Some(&files)), State::UpToDate);
        assert_eq!(
            state_of("keenable", &dir, None),
            State::Foreign { same: true }
        );
        // A file an older version wrote that this one no longer ships.
        std::fs::write(dir.join("old.md"), "x").unwrap();
        let mut with_old = files.clone();
        with_old.push("old.md".into());
        assert_eq!(state_of("keenable", &dir, Some(&with_old)), State::Outdated);
        std::fs::write(dir.join("SKILL.md"), "edited").unwrap();
        assert_eq!(state_of("keenable", &dir, Some(&files)), State::Outdated);
        assert_eq!(
            state_of("keenable", &dir, None),
            State::Foreign { same: false }
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}
