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
    skill_file!("keenable-monitors/SKILL.md"),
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
            SkillAgent::Cursor => "Grok Build",
            SkillAgent::Gemini => "Gemini CLI",
            SkillAgent::Opencode => "OpenCode",
            SkillAgent::Windsurf => "Windsurf",
            SkillAgent::Devin => "Devin",
            SkillAgent::Copilot => "GitHub Copilot",
        }
    }

    /// The agent's own folder under the home directory: it counts as
    /// installed when this exists. Claude Code honors `CLAUDE_CONFIG_DIR`,
    /// OpenCode and Devin `XDG_CONFIG_HOME`, as the agents do (not under a
    /// `KEENABLE_HOME` override, which isolates everything).
    fn detect_dir(self, home: &Path) -> PathBuf {
        match self {
            SkillAgent::ClaudeCode => {
                profile_override("CLAUDE_CONFIG_DIR").unwrap_or_else(|| home.join(".claude"))
            }
            SkillAgent::Codex => home.join(".codex"),
            SkillAgent::Cursor => home.join(".cursor"),
            SkillAgent::Gemini => home.join(".gemini"),
            SkillAgent::Opencode => xdg_config(home).join("opencode"),
            SkillAgent::Windsurf => home.join(".codeium").join("windsurf"),
            SkillAgent::Devin => xdg_config(home).join("devin"),
            SkillAgent::Copilot => home.join(".copilot"),
        }
    }

    /// The user-level skills directory (with the overrides of `detect_dir`).
    fn global_dir(self, home: &Path) -> PathBuf {
        match self {
            SkillAgent::Codex => home.join(".agents").join("skills"),
            _ => self.detect_dir(home).join("skills"),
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

/// An agent's profile folder from `var`, when set to an absolute path and
/// no `KEENABLE_HOME` override is in effect.
fn profile_override(var: &str) -> Option<PathBuf> {
    if std::env::var_os("KEENABLE_HOME").is_some_and(|v| !v.is_empty()) {
        return None;
    }
    std::env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

/// `XDG_CONFIG_HOME`, else `~/.config`.
fn xdg_config(home: &Path) -> PathBuf {
    profile_override("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"))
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
    /// A folder (or a link) this command did not install; `same`: its files
    /// equal this build's (for example from `npx skills add`).
    Foreign { same: bool },
    /// A link, or something that is not a plain file or folder, where the
    /// skill's files go; or a folder installed here that now resolves to
    /// another place. Writing or deleting there would change files outside
    /// the folder the plan names, so it is left alone (`--force` replaces
    /// links in a folder it is told to replace).
    Conflict(String),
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

/// The skills-folder layouts `setup skills` writes into, relative to the
/// home directory or a project root (`.claude/skills`, `.agents/skills`, …).
fn skill_root_layouts() -> Vec<PathBuf> {
    // The default user-level folders (overrides aside) and the project ones.
    [
        ".claude/skills",
        ".agents/skills",
        ".cursor/skills",
        ".gemini/skills",
        ".config/opencode/skills",
        ".codeium/windsurf/skills",
        ".config/devin/skills",
        ".copilot/skills",
        ".windsurf/skills",
        ".devin/skills",
    ]
    .iter()
    .map(PathBuf::from)
    .collect()
}

/// A recorded skill folder is used only when it is absolute, named after a
/// skill this CLI ships, and inside a skills folder of a supported layout
/// (`…/.claude/skills/keenable-search`), for the same reason: a record that
/// names any other folder (say a `keenable-cli` checkout) is never acted on.
fn is_skill_dir(dir: &Path) -> bool {
    let named = dir
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| skill_names().contains(&n));
    let in_root = dir.parent().is_some_and(|parent| {
        skill_root_layouts().iter().any(|l| parent.ends_with(l))
            || config::home_dir().is_some_and(|home| {
                let home = absolute(&home);
                SkillAgent::ALL
                    .iter()
                    .any(|a| a.global_dir(&home) == parent)
            })
    });
    dir.is_absolute() && named && in_root
}

/// Why a record can't be used, if it can't. A record is used whole or not
/// at all: a bad file name never lets the rest of it through.
fn record_problem(r: &config::SkillRecord) -> Option<String> {
    if !is_skill_dir(&r.dir) {
        return Some(format!(
            "folder {:?} is not a keenable skill folder in an agent's skills folder",
            r.dir.display().to_string()
        ));
    }
    if !r.real.as_deref().is_some_and(Path::is_absolute) {
        return Some(format!("{} has no resolved path", r.dir.display()));
    }
    if let Some(bad) = r.files.iter().find(|f| !is_safe_rel(f)) {
        return Some(format!("{bad:?} is not a path inside {}", r.dir.display()));
    }
    None
}

/// The valid `managed_skills` records, and a description of each invalid
/// one. A config that can't be read is exit 1: an empty answer would make
/// `--remove` report that nothing is installed.
fn load_records() -> (Vec<config::SkillRecord>, Vec<String>) {
    let all = config::managed_skills_checked().unwrap_or_else(|(path, why)| {
        exit_error(
            &format!(
                "Can't read the installed-skills record in {}: {why}",
                ui::one_line(&path.display().to_string())
            ),
            "Fix or remove the file, then run the command again",
        )
    });
    let mut valid = Vec::new();
    let mut invalid = Vec::new();
    for r in all {
        match record_problem(&r) {
            None => valid.push(r),
            Some(why) => invalid.push(why),
        }
    }
    (valid, invalid)
}

fn warn_invalid(invalid: &[String]) {
    for why in invalid {
        ui::warning(&format!(
            "Ignoring a managed_skills entry in {}: {}",
            config::config_file_shown(),
            ui::one_line(why)
        ));
    }
}

/// `dir` with every link in its existing ancestors resolved (the folder
/// itself need not exist). None when no ancestor can be resolved.
fn real_path(dir: &Path) -> Option<PathBuf> {
    let mut rest: Vec<&std::ffi::OsStr> = Vec::new();
    let mut cur = dir;
    loop {
        if let Ok(real) = std::fs::canonicalize(cur) {
            return Some(rest.iter().rev().fold(real, |p, c| p.join(c)));
        }
        rest.push(cur.file_name()?);
        cur = cur.parent()?;
    }
}

fn is_link(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|m| m.file_type().is_symlink())
}

/// The first link, or non-file / non-folder, on the way from `dir` to
/// `dir/rel` (the folder itself excluded), or at `dir/rel` itself.
fn link_inside(dir: &Path, rel: &str) -> Option<PathBuf> {
    let mut path = dir.to_path_buf();
    let parts: Vec<_> = Path::new(rel).components().collect();
    for (i, part) in parts.iter().enumerate() {
        path.push(part);
        let Ok(meta) = path.symlink_metadata() else {
            return None;
        };
        let last = i + 1 == parts.len();
        let ok = if last { meta.is_file() } else { meta.is_dir() };
        if meta.file_type().is_symlink() || !ok {
            return Some(path);
        }
    }
    None
}

/// Whether `path` is a plain file whose bytes are exactly `content`. Reads
/// at most one byte more than `content`, and never opens anything that is
/// not a plain file (a named pipe would block, a huge file would fill memory).
fn file_matches(path: &Path, content: &str) -> bool {
    use std::io::Read;
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return false;
    }
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    let mut buf = Vec::with_capacity(content.len() + 1);
    file.take(content.len() as u64 + 1)
        .read_to_end(&mut buf)
        .is_ok_and(|_| buf == content.as_bytes())
}

/// Whether every file of `skill` in `dir` equals this build's.
fn files_match(skill: &str, dir: &Path) -> bool {
    files_of(skill)
        .iter()
        .all(|(rel, content)| file_matches(&dir.join(rel), content))
}

fn state_of(skill: &str, dir: &Path, record: Option<&config::SkillRecord>) -> State {
    let Ok(meta) = dir.symlink_metadata() else {
        return State::Missing;
    };
    if meta.file_type().is_symlink() {
        // Ours never: setup skills writes real folders. A link here was
        // made by something else (`npx skills add`, a dotfiles manager).
        return State::Foreign {
            same: files_match(skill, dir),
        };
    }
    if !meta.is_dir() {
        return State::Conflict(format!(
            "{} is not a folder",
            ui::one_line(&display_path(dir))
        ));
    }
    let current: Vec<&str> = files_of(skill).iter().map(|(rel, _)| *rel).collect();
    let recorded: Vec<&str> = record
        .map(|r| r.files.iter().map(String::as_str).collect())
        .unwrap_or_default();
    if let Some(link) = current
        .iter()
        .chain(&recorded)
        .find_map(|rel| link_inside(dir, rel))
    {
        return State::Conflict(format!(
            "{} is a link or not a plain file",
            ui::one_line(&display_path(&link))
        ));
    }
    let same = files_match(skill, dir);
    let Some(record) = record else {
        return State::Foreign { same };
    };
    if record.real.as_deref() != real_path(dir).as_deref() {
        return State::Conflict(format!(
            "{} was installed at {} and now resolves elsewhere",
            ui::one_line(&display_path(dir)),
            ui::one_line(
                &record
                    .real
                    .as_deref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default()
            )
        ));
    }
    let stale = recorded
        .iter()
        .any(|f| !current.contains(f) && dir.join(f).exists());
    if same && !stale {
        State::UpToDate
    } else {
        State::Outdated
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

/// `path` made absolute against the current directory (a relative
/// `KEENABLE_HOME` would otherwise record folders that can't be checked).
fn absolute(path: &Path) -> PathBuf {
    if path.is_absolute() {
        return path.to_path_buf();
    }
    std::env::current_dir()
        .map(|cwd| cwd.join(path))
        .unwrap_or_else(|_| path.to_path_buf())
}

fn home_or_exit() -> PathBuf {
    config::home_dir().map(|h| absolute(&h)).unwrap_or_else(|| {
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

/// Hold the setup lock for the rest of the run, or stop.
fn lock_or_exit() -> std::fs::File {
    config::lock_setup().unwrap_or_else(|| {
        exit_error(
            &format!(
                "Could not lock {}",
                ui::one_line(&config::keenable_file_shown("setup.lock"))
            ),
            "Check that the folder is writable, then run the command again",
        )
    })
}

fn exit_plan_changed() -> ! {
    exit_error(
        "The skills folders changed while the command waited for confirmation",
        "Nothing was changed. Run the command again to see the new plan",
    )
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
#[derive(Debug, PartialEq, Eq, Clone)]
enum Action {
    Install,
    Update,
    Replace,
    UpToDate,
    SkipForeign { same: bool },
    SkipConflict(String),
}

#[derive(Debug, PartialEq, Eq)]
struct Planned {
    skill: &'static str,
    dir: PathBuf,
    /// `dir` with links resolved when the plan was made: shown in the plan
    /// and compared under the lock, so a redirect after the prompt aborts.
    real: Option<PathBuf>,
    agents: String,
    touches_claude_code: bool,
    action: Action,
    /// Files the update overwrites or deletes that aren't as keenable wrote
    /// them: copied to `skill-backups` first.
    edited: Vec<String>,
}

/// The files of an outdated skill whose text an update would lose: those
/// that differ from this build's, unless their recorded hash shows they are
/// just as an earlier version wrote them. Without a hash (installed before
/// 0.16.0) the two can't be told apart, so the file counts as edited.
fn edited_files(skill: &str, record: &config::SkillRecord) -> Vec<String> {
    let current = files_of(skill);
    let mut names: Vec<&str> = current.iter().map(|(rel, _)| *rel).collect();
    for f in &record.files {
        if !names.contains(&f.as_str()) {
            names.push(f);
        }
    }
    names
        .into_iter()
        .filter(|rel| is_edited(skill, record, rel))
        .map(String::from)
        .collect()
}

/// Whether `rel` is a plain file that is neither this build's text nor what
/// keenable last wrote there.
fn is_edited(skill: &str, record: &config::SkillRecord, rel: &str) -> bool {
    let path = record.dir.join(rel);
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return false;
    }
    let as_shipped = files_of(skill)
        .iter()
        .any(|(name, content)| *name == rel && file_matches(&path, content));
    let as_written = record
        .hashes
        .get(rel)
        .is_some_and(|h| small_file_hash(&path).as_ref() == Some(h));
    !as_shipped && !as_written
}

/// FNV-1a of a skill file's bytes: it only has to notice an edit.
fn content_hash(bytes: &[u8]) -> String {
    format!("{:016x}", crate::daemon::fnv1a(bytes))
}

/// No skill file keenable writes comes near this size.
const MAX_SKILL_FILE_BYTES: u64 = 1024 * 1024;

/// The hash of a file, or None when it can't be read or is larger than any
/// skill file: planning never reads such a file through.
fn small_file_hash(path: &Path) -> Option<String> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() > MAX_SKILL_FILE_BYTES {
        return None;
    }
    copy_hashed(file.take(MAX_SKILL_FILE_BYTES + 1), std::io::sink()).ok()
}

/// The hash of a file of any size, or None when it can't be read.
fn file_hash(path: &Path) -> Option<String> {
    copy_hashed(std::fs::File::open(path).ok()?, std::io::sink()).ok()
}

/// Copy `from` to `to` and return the `content_hash` of the bytes. A chunk
/// at a time: a file put in place of a skill's can have any size.
fn copy_hashed(
    mut from: impl std::io::Read,
    mut to: impl std::io::Write,
) -> std::io::Result<String> {
    let mut hash = crate::daemon::FNV1A_START;
    let mut buf = vec![0; 64 * 1024];
    loop {
        match from.read(&mut buf) {
            Ok(0) => return Ok(format!("{hash:016x}")),
            Ok(n) => {
                to.write_all(&buf[..n])?;
                hash = crate::daemon::fnv1a_from(hash, &buf[..n]);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

/// The hash of each file copied to the backup, by its path in the skill.
type Copies = std::collections::BTreeMap<String, String>;

/// Copy the edited files of `p` to `backup` (a folder this run created),
/// under the skill folder's own path, so skills of the same name in two
/// agents don't collide. Never follows a link or replaces a file there.
/// `copies` gets each finished copy, also when a later one fails.
fn back_up_edited(p: &Planned, backup: &Path, copies: &mut Copies) -> std::io::Result<()> {
    let folder: PathBuf = p
        .dir
        .components()
        .filter(|c| matches!(c, std::path::Component::Normal(_)))
        .collect();
    for rel in &p.edited {
        let from = std::fs::File::open(p.dir.join(rel))?;
        let to = folder.join(rel);
        make_parents(backup, &to, false)?;
        let to = backup.join(&to);
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&to)?;
        // Half a copy must not look like a backup.
        let hash = copy_hashed(from, file).inspect_err(|_| {
            let _ = std::fs::remove_file(&to);
        })?;
        copies.insert(rel.clone(), hash);
    }
    Ok(())
}

/// Refuse to overwrite or delete `rel` when it holds text that is not in
/// the backup: an editor may save while the command runs.
fn check_backed_up(
    p: &Planned,
    record: &config::SkillRecord,
    rel: &str,
    copies: &Copies,
) -> std::io::Result<()> {
    if !is_edited(p.skill, record, rel) {
        return Ok(());
    }
    let path = p.dir.join(rel);
    if copies
        .get(rel)
        .is_some_and(|copied| file_hash(&path).as_ref() == Some(copied))
    {
        return Ok(());
    }
    Err(conflict(
        &path,
        "changed while the command ran; run it again to back it up first",
    ))
}

/// Whether `dir` is, after links, Claude Code's user skills folder, or a
/// folder named `.claude/skills`: then installing there grants Claude Code
/// the skills' `allowed-tools`, whichever agent the target was named for.
fn reaches_claude_code(dir: &Path, home: &Path) -> bool {
    let real = real_path(dir);
    let claude = real_path(&SkillAgent::ClaudeCode.global_dir(home));
    (real.is_some() && real == claude)
        || [Some(dir.to_path_buf()), real]
            .iter()
            .flatten()
            .any(|p| p.ends_with(Path::new(".claude").join("skills")))
}

fn plan_install(targets: &[Target], home: &Path, force: bool) -> Vec<Planned> {
    let (records, _) = load_records();
    let mut plan = Vec::new();
    for target in targets {
        let touches_claude_code = target.agents.contains(&SkillAgent::ClaudeCode)
            || reaches_claude_code(&target.dir, home);
        for skill in skill_names() {
            let dir = target.dir.join(skill);
            let record = records.iter().find(|r| r.dir == dir);
            let action = match state_of(skill, &dir, record) {
                State::Missing => Action::Install,
                State::UpToDate => Action::UpToDate,
                State::Outdated => Action::Update,
                State::Foreign { same } if !force => Action::SkipForeign { same },
                State::Foreign { .. } => Action::Replace,
                State::Conflict(_) if force && record.is_none() => Action::Replace,
                State::Conflict(why) => Action::SkipConflict(why),
            };
            let edited = match (&action, record) {
                (Action::Update, Some(record)) => edited_files(skill, record),
                _ => Vec::new(),
            };
            plan.push(Planned {
                skill,
                edited,
                real: real_path(&dir),
                dir,
                agents: target.agent_names(),
                touches_claude_code,
                action,
            });
        }
    }
    plan
}

fn print_install_plan(targets: &[Target], plan: &[Planned]) {
    ui::label("Planned changes");
    for target in targets {
        // The resolved folder the plan captured (the first skill's parent).
        let shown_real = plan
            .iter()
            .find(|p| p.dir.parent() == Some(target.dir.as_path()))
            .and_then(|p| p.real.as_deref().and_then(Path::parent))
            .filter(|real| *real != target.dir)
            .map(|real| format!(" → {}", ui::one_line(&real.display().to_string())))
            .unwrap_or_default();
        ui::label(&format!(
            "{} ({}{shown_real})",
            target.agent_names(),
            ui::one_line(&display_path(&target.dir)),
        ));
        for p in plan
            .iter()
            .filter(|p| p.dir.parent() == Some(target.dir.as_path()))
        {
            let line = match &p.action {
                Action::Install => format!("{}: install", p.skill),
                Action::Update => format!("{}: update to this CLI's version", p.skill),
                Action::Replace => format!(
                    "{}: replace (not installed by keenable; --force): its files are overwritten, links in it replaced, other files kept",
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
                Action::SkipConflict(why) => format!("{}: left alone: {why}", p.skill),
            };
            match p.action {
                Action::Install | Action::Update | Action::Replace => ui::sub_info(&line),
                Action::UpToDate | Action::SkipForeign { same: true } => ui::sub_done(&line),
                Action::SkipForeign { same: false } | Action::SkipConflict(_) => {
                    ui::sub_warning(&line)
                }
            }
            if !p.edited.is_empty() {
                ui::sub_warning(&format!(
                    "{}: {} may hold your edits; a copy goes to {} first",
                    p.skill,
                    p.edited.join(", "),
                    ui::one_line(&config::keenable_file_shown("skill-backups"))
                ));
            }
        }
    }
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
    // The record stores paths as text: a folder name that isn't valid
    // UTF-8 wouldn't round-trip, and removal would look somewhere else.
    if let Some(bad) = targets.iter().find(|t| t.dir.to_str().is_none()) {
        exit_error(
            &format!(
                "{} is not valid UTF-8, so keenable can't record what it installs there",
                ui::one_line(&bad.dir.display().to_string())
            ),
            "Install from a folder whose path is valid UTF-8",
        );
    }
    let (_, invalid) = load_records();
    warn_invalid(&invalid);
    let plan = plan_install(&targets, &home, req.force);
    print_install_plan(&targets, &plan);

    let writes = |plan: &[Planned]| -> Vec<usize> {
        (0..plan.len())
            .filter(|&i| {
                matches!(
                    plan[i].action,
                    Action::Install | Action::Update | Action::Replace
                )
            })
            .collect()
    };
    if writes(&plan).is_empty() {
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
    let touches_claude = writes(&plan).iter().any(|&i| plan[i].touches_claude_code);
    if !confirm(req.yes, touches_claude, true) {
        return;
    }
    config::ensure_config_can_be_written();
    // Re-check under the lock: another run, or a folder made while the
    // prompt was open, must not be overwritten on the strength of a plan
    // that no longer holds.
    let _lock = lock_or_exit();
    if plan_install(&targets, &home, req.force) != plan {
        exit_plan_changed();
    }

    eprintln!();
    let mut ok = true;
    // One folder per run, made when the first file needs it, so an earlier
    // backup is never overwritten.
    let mut backup: Option<PathBuf> = None;
    let mut saved: Vec<String> = Vec::new();
    for i in writes(&plan) {
        let p = &plan[i];
        let mut changes = Vec::new();
        // No copy, no update: the edits would be lost.
        let mut copies = Copies::new();
        let backed_up = if p.edited.is_empty() {
            Ok(())
        } else {
            match &backup {
                Some(dir) => Ok(dir.clone()),
                None => config::create_skill_backup_dir(),
            }
            .and_then(|dir| back_up_edited(p, backup.insert(dir), &mut copies))
        };
        saved.extend(copies.keys().map(|rel| format!("{}/{rel}", p.skill)));
        let result = backed_up.and_then(|()| write_skill(p, &copies, &mut changes));
        // Whatever was written is logged, even when a later step failed.
        change_log::record("setup skills", &p.agents, &p.dir, changes);
        match result {
            Ok(()) => ui::success(&format!(
                "{} → {}",
                p.skill,
                ui::one_line(&display_path(&p.dir))
            )),
            Err(e) => {
                ok = false;
                ui::error(&format!(
                    "{}: could not write {}: {}",
                    p.skill,
                    ui::one_line(&display_path(&p.dir)),
                    ui::one_line(&e.to_string())
                ));
            }
        }
    }
    eprintln!();
    if let Some(backup) = backup.as_ref().filter(|_| !saved.is_empty()) {
        ui::hint(&format!(
            "Copied to {}: {}",
            ui::one_line(&display_path(backup)),
            saved.join(", ")
        ));
    }
    if !ok {
        ui::hint(&format!(
            "Fix the error above and run the command again; {} removes only the files it wrote",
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

/// Remove a link (to a file or a folder) itself, never what it points at.
fn remove_link(path: &Path) -> std::io::Result<()> {
    std::fs::remove_file(path).or_else(|_| std::fs::remove_dir(path))
}

fn conflict(path: &Path, what: &str) -> std::io::Error {
    std::io::Error::other(format!("{} {what}", display_path(path)))
}

/// Make the folders on the way to `dir/rel` (exclusive), never following a
/// link: a link on the way is removed when `replace`, else an error.
fn make_parents(dir: &Path, rel: &Path, replace: bool) -> std::io::Result<()> {
    let mut path = dir.to_path_buf();
    let parts: Vec<_> = rel.components().collect();
    for part in &parts[..parts.len().saturating_sub(1)] {
        path.push(part);
        match path.symlink_metadata() {
            Ok(m) if m.file_type().is_symlink() && replace => remove_link(&path)?,
            Ok(m) if m.file_type().is_symlink() => return Err(conflict(&path, "is a link")),
            Ok(m) if m.is_dir() => continue,
            Ok(_) => return Err(conflict(&path, "is not a folder")),
            Err(_) => {}
        }
        std::fs::create_dir(&path)?;
    }
    Ok(())
}

/// Write one skill folder. Ownership is recorded file by file, each file
/// only after it was written, so a failure never makes `--remove` delete a
/// file this command never wrote. `changes` collects what was done, for
/// the log, even when it fails half way.
fn write_skill(p: &Planned, copies: &Copies, changes: &mut Vec<Value>) -> std::io::Result<()> {
    let replace = p.action == Action::Replace;
    let (records, _) = load_records();
    let mut record = records
        .into_iter()
        .find(|r| r.dir == p.dir)
        .unwrap_or_else(|| config::SkillRecord {
            dir: p.dir.clone(),
            real: None,
            files: Vec::new(),
            hashes: Default::default(),
        });
    let owned_before = record.files.clone();

    // A link where the folder goes is replaced by a real folder (with
    // --force: the plan said so), never written through.
    match p.dir.symlink_metadata() {
        Ok(m) if m.file_type().is_symlink() => {
            if !replace {
                return Err(conflict(&p.dir, "is a link"));
            }
            remove_link(&p.dir)?;
            std::fs::create_dir_all(&p.dir)?;
        }
        Ok(m) if m.is_dir() => {}
        Ok(_) => return Err(conflict(&p.dir, "is not a folder")),
        Err(_) => std::fs::create_dir_all(&p.dir)?,
    }
    record.real = real_path(&p.dir);

    let files = files_of(p.skill);
    let names: Vec<String> = files.iter().map(|(rel, _)| rel.to_string()).collect();
    for (rel, content) in &files {
        let path = p.dir.join(rel);
        make_parents(&p.dir, Path::new(rel), replace)?;
        let meta = path.symlink_metadata().ok();
        if meta.as_ref().is_some_and(|m| m.file_type().is_symlink()) {
            if !replace {
                return Err(conflict(&path, "is a link"));
            }
            remove_link(&path)?;
        } else if meta.as_ref().is_some_and(|m| !m.is_file()) {
            return Err(conflict(&path, "is not a plain file"));
        }
        let existed = path.symlink_metadata().is_ok();
        if existed && file_matches(&path, content) {
            // Same bytes already: claim it only where it was ours or the
            // folder is being replaced.
            if replace && !record.files.iter().any(|f| f == rel) {
                record.files.push(rel.to_string());
                config::set_skill_record(&record);
            }
            continue;
        }
        if !replace {
            check_backed_up(p, &record, rel, copies)?;
        }
        config::atomic_write(&path, content, false)?;
        changes.push(json!({"op": if existed { "set" } else { "add" }, "key": rel}));
        record
            .hashes
            .insert(rel.to_string(), content_hash(content.as_bytes()));
        // Recorded only once written: a failed write never hands --remove a
        // name it didn't create (a file put there later is the user's).
        if !record.files.iter().any(|f| f == rel) {
            record.files.push(rel.to_string());
            config::set_skill_record(&record);
        }
    }
    for stale in owned_before.iter().filter(|f| !names.contains(f)) {
        let path = p.dir.join(stale);
        if link_inside(&p.dir, stale).is_none() && path.is_file() {
            check_backed_up(p, &record, stale, copies)?;
            std::fs::remove_file(&path)?;
            changes.push(json!({"op": "remove", "key": stale}));
            prune_empty_dirs(path.parent(), &p.dir);
        }
        record.files.retain(|f| f != stale);
    }
    config::set_skill_record(&record);
    Ok(())
}

/// Remove `from` and its parents while they are empty, up to and including
/// `stop`.
fn prune_empty_dirs(from: Option<&Path>, stop: &Path) {
    let mut dir = from;
    while let Some(d) = dir {
        if !d.starts_with(stop) || is_link(d) || std::fs::remove_dir(d).is_err() {
            return;
        }
        if d == stop {
            return;
        }
        dir = d.parent();
    }
}

/// The records `--remove` acts on: all, or those in the `--agent` /
/// `--project` folders.
fn selected_records(
    req: &SkillsRequest,
    records: Vec<config::SkillRecord>,
) -> Vec<config::SkillRecord> {
    if req.agents.is_empty() && !req.project {
        return records;
    }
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
    records
        .into_iter()
        .filter(|r| r.dir.parent().is_some_and(|p| dirs.iter().any(|t| t == p)))
        .collect()
}

/// Why a recorded folder can't be removed safely, if it can't: it became a
/// link, or it resolves to another place than where it was installed.
fn removal_conflict(r: &config::SkillRecord) -> Option<String> {
    if is_link(&r.dir) {
        return Some("is now a link that keenable didn't make".into());
    }
    if r.dir.symlink_metadata().is_ok() && real_path(&r.dir) != r.real {
        return Some("now resolves to another place than where it was installed".into());
    }
    None
}

/// What `--remove` will do in one recorded folder, worked out from the
/// record and the files as they are: recomputed under the lock and compared,
/// so a file that appears, disappears or turns into a link while the prompt
/// is open aborts the run instead of being deleted unseen.
#[derive(Debug, PartialEq, Eq)]
struct Removal {
    record: config::SkillRecord,
    /// The folder became a link or resolves elsewhere: forget, touch nothing.
    conflict: Option<String>,
    /// Recorded plain files that are there: deleted.
    delete: Vec<String>,
    /// Recorded paths that are links or not plain files: left alone.
    skip: Vec<PathBuf>,
    /// The folder's resolved path when the plan was made.
    real: Option<PathBuf>,
}

fn removal_plan(selected: &[config::SkillRecord]) -> Vec<Removal> {
    selected
        .iter()
        .map(|r| {
            let conflict = removal_conflict(r);
            let (mut delete, mut skip) = (Vec::new(), Vec::new());
            if conflict.is_none() {
                for f in &r.files {
                    match link_inside(&r.dir, f) {
                        Some(link) => skip.push(link),
                        None if r.dir.join(f).is_file() => delete.push(f.clone()),
                        None => {}
                    }
                }
            }
            Removal {
                record: r.clone(),
                conflict,
                delete,
                skip,
                real: real_path(&r.dir),
            }
        })
        .collect()
}

fn remove(req: &SkillsRequest) {
    let (records, invalid) = load_records();
    warn_invalid(&invalid);
    let selected = selected_records(req, records);
    if selected.is_empty() {
        eprintln!();
        ui::success("No skills installed by keenable to remove");
        eprintln!();
        return;
    }
    let plan = removal_plan(&selected);

    ui::label("Planned changes");
    for item in &plan {
        let shown = ui::one_line(&display_path(&item.record.dir));
        if let Some(why) = &item.conflict {
            ui::sub_warning(&format!("{shown}: left alone and forgotten: it {why}"));
            continue;
        }
        let real = item
            .real
            .as_deref()
            .filter(|real| *real != item.record.dir)
            .map(|real| format!(" → {}", ui::one_line(&real.display().to_string())))
            .unwrap_or_default();
        let n = item.delete.len();
        ui::sub_info(&format!(
            "{shown}{real}: remove {n} file{} keenable wrote",
            if n == 1 { "" } else { "s" }
        ));
        for link in &item.skip {
            ui::sub_warning(&format!(
                "{}: a link or not a plain file; left alone",
                ui::one_line(&display_path(link))
            ));
        }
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
    let _lock = lock_or_exit();
    let (now, _) = load_records();
    let now = selected_records(req, now);
    if now != selected || removal_plan(&now) != plan {
        exit_plan_changed();
    }

    eprintln!();
    let mut ok = true;
    for item in &plan {
        let r = &item.record;
        let shown = ui::one_line(&display_path(&r.dir));
        if let Some(why) = &item.conflict {
            config::set_skill_record(&config::SkillRecord {
                files: Vec::new(),
                ..r.clone()
            });
            ui::warning(&format!("{shown} {why}: left alone, and forgotten"));
            continue;
        }
        let mut changes = Vec::new();
        let mut failed: Vec<String> = Vec::new();
        let mut last_error = None;
        // Only what the confirmed plan marked for deletion.
        for f in &item.delete {
            let path = r.dir.join(f);
            match std::fs::remove_file(&path) {
                Ok(()) => {
                    changes.push(json!({"op": "remove", "key": f}));
                    prune_empty_dirs(path.parent(), &r.dir);
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    failed.push(f.clone());
                    last_error = Some(e);
                }
            }
        }
        change_log::record("setup skills --remove", "skills", &r.dir, changes);
        // A retry may delete only what this run failed to: files deleted
        // (or found gone) are dropped from the record, so one put back
        // later is never deleted by the retry.
        config::set_skill_record(&config::SkillRecord {
            files: failed.clone(),
            ..r.clone()
        });
        match last_error {
            None => {
                let kept = r.dir.exists();
                ui::success(&format!(
                    "Removed {shown}{}",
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
                    "Could not remove {} in {shown}: {}",
                    failed.join(", "),
                    ui::one_line(&e.to_string())
                ));
            }
        }
    }
    eprintln!();
    if !ok {
        ui::hint(
            "Fix the error above and run the command again: only the files that failed are kept in the record",
        );
        eprintln!();
        std::process::exit(1);
    }
}

/// Whether to go ahead. `--yes` always does; `KEENABLE_YES` does too,
/// except when an agent inside Claude Code installs skills into Claude Code:
/// the skills pre-approve `keenable search` / `fetch` (`allowed-tools`), so that is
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
            "Running inside Claude Code, and the skills pre-approve `keenable search` and `fetch` there: \
             only --yes on the command line skips the question (not KEENABLE_YES)",
        );
    } else if env::yes_or(false) {
        return true;
    }
    if !std::io::stdin().is_terminal() || !std::io::stderr().is_terminal() {
        ui::error("Confirmation needed, but stdin or stderr is not a terminal");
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
    match selection {
        Ok(Some(0)) => true,
        Ok(_) => {
            eprintln!();
            ui::info("Cancelled.");
            eprintln!();
            false
        }
        Err(e) => exit_error(
            &format!(
                "Could not show the confirmation prompt: {}",
                ui::one_line(&e.to_string())
            ),
            "Nothing was changed. Re-run in a terminal, or with --yes once the user has agreed",
        ),
    }
}

/// `keenable setup` without a subcommand: the skills status of every
/// detected agent (user level) and of projects skills were installed in,
/// then the next step. Read-only.
pub fn status() {
    ui::header("keenable setup");
    let home = home_or_exit();
    let (managed, invalid) = load_records();
    warn_invalid(&invalid);
    let agents = detected_agents(&home);
    let targets = targets_for(&agents, &home, None);
    let names = skill_names();

    ui::label("Agent skills");
    if targets.is_empty() {
        ui::info("No coding agents detected.");
    }
    // Each detected agent's user folder, then each other folder skills were
    // installed into (project folders), so drift there is reported too.
    let mut folders: Vec<(String, PathBuf, String)> = targets
        .iter()
        .map(|t| {
            (
                t.agent_names(),
                t.dir.clone(),
                "keenable setup skills".to_string(),
            )
        })
        .collect();
    for parent in managed.iter().filter_map(|r| r.dir.parent()) {
        if !folders.iter().any(|(_, d, _)| d == parent) {
            folders.push((
                "Project".to_string(),
                parent.to_path_buf(),
                "keenable setup skills --project (in that project)".to_string(),
            ));
        }
    }
    let mut next: Vec<String> = Vec::new();
    for (label, folder, fix) in &folders {
        let mut needs_install = false;
        let states: Vec<(&str, State)> = names
            .iter()
            .map(|&skill| {
                let dir = folder.join(skill);
                let record = managed.iter().find(|r| r.dir == dir);
                (skill, state_of(skill, &dir, record))
            })
            .collect();
        let shown = format!("{label} ({})", ui::one_line(&display_path(folder)));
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
            if !next.contains(fix) {
                next.push(fix.clone());
            }
            continue;
        }
        let has_conflict = states.iter().any(|(_, s)| matches!(s, State::Conflict(_)));
        if missing.is_empty() && outdated.is_empty() && foreign.is_empty() && !has_conflict {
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
                "From another CLI version, or edited: {}",
                outdated.join(", ")
            ));
            needs_install = true;
        }
        let conflicts: Vec<String> = states
            .iter()
            .filter_map(|(n, s)| match s {
                State::Conflict(why) => Some(format!("{n} ({why})")),
                _ => None,
            })
            .collect();
        if !conflicts.is_empty() {
            ui::sub_warning(&format!("Left alone: {}", conflicts.join("; ")));
        }
        if !foreign.is_empty() {
            ui::sub_warning(&format!(
                "Installed some other way, and different from this CLI's: {}",
                foreign.join(", ")
            ));
        }
        if needs_install && !next.contains(fix) {
            next.push(fix.clone());
        }
    }

    ui::label("MCP");
    ui::info(&format!(
        "{} shows and configures MCP in your clients (the same as {})",
        "keenable setup mcp".cyan(),
        "keenable configure-mcp".cyan()
    ));
    eprintln!();
    for fix in &next {
        ui::hint(&format!("Next: {}", fix.cyan()));
    }
    if !next.is_empty() {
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

    /// The `allowed-tools` entries a skill may carry (without the closing
    /// parenthesis): read-only commands only.
    const ALLOWED_TOOLS: &[&str] = &[
        "Bash(keenable search *",
        "Bash(keenable fetch *",
        "Bash(keenable status",
        "Bash(keenable doctor",
        "Bash(keenable --version",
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
            // Least privilege: only the read-only commands the skills teach.
            // A blanket `Bash(keenable *)` would pre-approve configure-mcp,
            // reset, logout and monitors delete --yes while a skill is active.
            let allowed = get("allowed-tools");
            assert!(!allowed.is_empty(), "{skill}: allowed-tools");
            for entry in allowed
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .split(") ")
            {
                let entry = entry.trim_end_matches(')');
                assert!(
                    ALLOWED_TOOLS.contains(&entry),
                    "{skill}: allowed-tools entry {entry:?} is not in ALLOWED_TOOLS"
                );
            }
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

    /// The lines of `text` outside fenced code blocks, per CommonMark: a fence is 3+ backticks
    /// or tildes after at most 3 spaces; only the same character, at least as many, closes it.
    fn outside_fences(text: &str) -> String {
        fn fence(line: &str) -> Option<(char, usize, &str)> {
            let trimmed = line.trim_start_matches(' ');
            if line.len() - trimmed.len() > 3 {
                return None;
            }
            let c = trimmed.chars().next().filter(|c| *c == '`' || *c == '~')?;
            let n = trimmed.chars().take_while(|x| *x == c).count();
            (n >= 3).then(|| (c, n, &trimmed[n..]))
        }
        let mut open: Option<(char, usize)> = None;
        let mut out = Vec::new();
        for line in text.lines() {
            match (open, fence(line)) {
                (None, Some((c, n, info))) if !(c == '`' && info.contains('`')) => {
                    open = Some((c, n));
                }
                (Some((c, n)), Some((c2, n2, rest)))
                    if c2 == c && n2 >= n && rest.trim().is_empty() =>
                {
                    open = None;
                }
                (None, _) => out.push(line),
                (Some(_), _) => {}
            }
        }
        out.join("\n")
    }

    #[test]
    fn outside_fences_follows_commonmark_closing_rules() {
        let text = "a [x](one)\n````text\n```\n[x](inner)\n```\n````\nb [x](two)\n~~~\n```\n[x](tilde)\n~~~~\nc [x](three)";
        assert_eq!(outside_fences(text), "a [x](one)\nb [x](two)\nc [x](three)");
        // A fence left open hides the rest of the file, as CommonMark renders it.
        assert_eq!(outside_fences("p\n```\n[x](y)"), "p");
        // Four spaces of indent is not a fence; a closing fence takes no info string.
        assert_eq!(outside_fences("    ```\nq"), "    ```\nq");
        assert_eq!(outside_fences("```\n``` text\n```\nr"), "r");
    }

    #[test]
    fn relative_links_point_at_files_of_the_same_skill() {
        for file in SKILL_FILES {
            let skill = file.path.split('/').next().unwrap();
            let base = Path::new(file.path).parent().unwrap();
            // Fenced blocks hold examples and templates, such as `[Title](url)`, not links.
            let prose = outside_fences(file.content);
            for (i, _) in prose.match_indices("](") {
                let rest = &prose[i + 2..];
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
        // Drop `> file` redirections, `2>&1` and a trailing `&`.
        let mut out = Vec::new();
        let mut skip = false;
        for w in words {
            if skip {
                skip = false;
            } else if w == ">" || w == ">>" || w == "2>" {
                skip = true;
            } else if w != "&" && w != "2>&1" {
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
            shell_words(r#"keenable monitors get mon_1 > "$OUT" 2>&1"#),
            ["keenable", "monitors", "get", "mon_1"]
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

    /// Split a shell line at ` | `, ` & ` and `; ` that are outside quotes, so
    /// `--jq '.a | .b' --objective "..."` stays one command.
    fn split_unquoted(line: &str) -> Vec<String> {
        let mut parts = Vec::new();
        let mut cur = String::new();
        let mut quote: Option<char> = None;
        let mut rest = line;
        while let Some(c) = rest.chars().next() {
            if quote.is_none()
                && let Some(sep) = [" | ", " & ", "; "]
                    .into_iter()
                    .find(|s| rest.starts_with(s))
            {
                parts.push(std::mem::take(&mut cur));
                rest = &rest[sep.len()..];
                continue;
            }
            // A backslash escapes the next character, except inside single quotes.
            if c == '\\' && quote != Some('\'') {
                cur.push(c);
                rest = &rest[1..];
                if let Some(next) = rest.chars().next() {
                    cur.push(next);
                    rest = &rest[next.len_utf8()..];
                }
                continue;
            }
            match quote {
                Some(q) if c == q => quote = None,
                None if c == '"' || c == '\'' => quote = Some(c),
                _ => {}
            }
            cur.push(c);
            rest = &rest[c.len_utf8()..];
        }
        parts.push(cur);
        parts
    }

    #[test]
    fn split_unquoted_keeps_quoted_pipes_and_splits_real_ones() {
        assert_eq!(
            split_unquoted(r#"keenable search q --jq '.a | .b' --objective "x; y" | head"#),
            [
                r#"keenable search q --jq '.a | .b' --objective "x; y""#,
                "head"
            ]
        );
        assert_eq!(split_unquoted("a & b; c"), ["a", "b", "c"]);
        // An escaped quote does not open or close a quote.
        assert_eq!(
            split_unquoted(r#"keenable search "a \" | b" --objective "x" | head"#),
            [r#"keenable search "a \" | b" --objective "x""#, "head"]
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
                for segment in split_unquoted(trimmed) {
                    let segment = segment.as_str();
                    let words = shell_words(segment);
                    if words.first().map(String::as_str) != Some("keenable") {
                        continue;
                    }
                    checked += 1;
                    match <crate::Cli as clap::Parser>::try_parse_from(&words) {
                        Ok(cli) => {
                            // Agents copy the examples they read: every search
                            // passes an objective.
                            if let crate::Commands::Search(search) = cli.command {
                                assert!(
                                    search
                                        .objective
                                        .as_deref()
                                        .is_some_and(|o| !o.trim().is_empty()),
                                    "{}: `{segment}` is a search without an --objective",
                                    file.path
                                );
                            }
                        }
                        Err(e) => {
                            use clap::error::ErrorKind;
                            assert!(
                                matches!(
                                    e.kind(),
                                    ErrorKind::DisplayVersion | ErrorKind::DisplayHelp
                                ),
                                "{}: `{segment}` does not parse:\n{e}",
                                file.path
                            );
                        }
                    }
                }
            }
        }
        assert!(checked > 20, "only {checked} commands found");
    }

    /// The text agents read about `--objective` is the standard description
    /// of the `objective` argument of the Keenable search tool, copied
    /// unchanged from keenable-sdk (`TOOL_FILTERS` in rust/src/tools.rs). Do
    /// not reword it here: change it there first.
    const OBJECTIVE_DESCRIPTION: &str = "Strongly encouraged: always fill this in. Write 2-3 natural sentences, with no field labels and no line breaks, that cover: the facts, figures, dates or names a useful page would state (only ones you actually know; never guess); task context the query does not state (who, where, when, eligibility, date window); which kinds of sources count or must be excluded; what is already established from earlier steps; and what is still unknown. Do not paste the conversation. At most 1,000 characters.";

    fn flat(text: &str) -> String {
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn objective_guidance_is_the_standard_description() {
        let want = flat(OBJECTIVE_DESCRIPTION);
        for path in [
            "keenable/SKILL.md",
            "keenable-search/SKILL.md",
            "keenable-research/SKILL.md",
        ] {
            let file = SKILL_FILES
                .iter()
                .find(|f| f.path == path)
                .unwrap_or_else(|| panic!("no skill file {path}"));
            assert!(
                flat(file.content).contains(&want),
                "{path} lacks the objective description"
            );
        }
        let reference = include_str!("../../docs/reference.md");
        assert!(
            flat(reference).contains(&want),
            "docs/reference.md lacks it"
        );

        // The rendered `search --help`; clap drops the final period of a doc comment.
        let mut cmd = <crate::Cli as clap::CommandFactory>::command();
        let search = cmd.find_subcommand_mut("search").expect("search command");
        let help = flat(&search.render_long_help().to_string());
        assert!(
            help.contains(want.trim_end_matches('.')),
            "--objective help lacks it: {help}"
        );
    }

    #[test]
    fn records_outside_a_skill_folder_are_never_used() {
        assert!(is_safe_rel("SKILL.md") && is_safe_rel("rules/install.md"));
        for bad in ["", "../x", "rules/../../x", "/etc/passwd", "./SKILL.md"] {
            assert!(!is_safe_rel(bad), "{bad}");
        }
        let base = std::env::temp_dir();
        assert!(is_skill_dir(&base.join(".claude/skills/keenable-search")));
        assert!(is_skill_dir(&base.join("proj/.agents/skills/keenable")));
        assert!(is_skill_dir(
            &base.join(".config/opencode/skills/keenable-fetch")
        ));
        assert!(!is_skill_dir(&base.join(".claude/skills/other")));
        assert!(!is_skill_dir(&base.join(".claude/skills/keenable-unknown")));
        // A folder named like a skill outside any skills folder (KR-16).
        assert!(!is_skill_dir(&base.join("work/keenable-cli")));
        assert!(!is_skill_dir(&base.join("work/keenable")));
        assert!(!is_skill_dir(Path::new("relative/.claude/skills/keenable")));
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
            "Codex, Grok Build, Gemini CLI, OpenCode, GitHub Copilot"
        );
        let global = targets_for(
            &[SkillAgent::ClaudeCode, SkillAgent::ClaudeCode],
            home,
            None,
        );
        assert_eq!(global.len(), 1);
        assert_eq!(global[0].dir, PathBuf::from("/h/.claude/skills"));
    }

    fn temp_base(name: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!("keenable-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        // Resolved, so `real` comparisons hold where the temp dir is a link
        // (macOS /var → /private/var).
        std::fs::canonicalize(base).unwrap()
    }

    fn install_files(dir: &Path, skill: &str) -> config::SkillRecord {
        for (rel, content) in files_of(skill) {
            let path = dir.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
        config::SkillRecord {
            dir: dir.to_path_buf(),
            real: real_path(dir),
            files: files_of(skill).iter().map(|(r, _)| r.to_string()).collect(),
            hashes: files_of(skill)
                .iter()
                .map(|(r, c)| (r.to_string(), content_hash(c.as_bytes())))
                .collect(),
        }
    }

    #[test]
    fn an_edit_is_told_apart_from_an_older_versions_text() {
        let base = temp_base("skill-edited");
        let dir = base.join("keenable");
        let mut record = install_files(&dir, "keenable");
        assert!(edited_files("keenable", &record).is_empty());
        // What an older version wrote, still as it wrote it.
        std::fs::write(dir.join("SKILL.md"), "older").unwrap();
        record
            .hashes
            .insert("SKILL.md".into(), content_hash(b"older"));
        assert!(edited_files("keenable", &record).is_empty());
        std::fs::write(dir.join("SKILL.md"), "older, with my note").unwrap();
        assert_eq!(edited_files("keenable", &record), ["SKILL.md"]);
        // No hash (a record from before 0.16.0): it may be an edit.
        std::fs::write(dir.join("SKILL.md"), "older").unwrap();
        record.hashes.clear();
        assert_eq!(edited_files("keenable", &record), ["SKILL.md"]);
        // A file this version no longer ships is deleted, so it counts too.
        std::fs::write(dir.join("old.md"), "mine").unwrap();
        record.files.push("old.md".into());
        assert_eq!(edited_files("keenable", &record), ["SKILL.md", "old.md"]);

        // An edit saved after the backup was made is not overwritten.
        let p = Planned {
            skill: "keenable",
            dir: dir.clone(),
            real: None,
            agents: String::new(),
            touches_claude_code: false,
            action: Action::Update,
            edited: vec!["SKILL.md".into()],
        };
        let backup = base.join("backup");
        std::fs::create_dir(&backup).unwrap();
        let mut copies = Copies::new();
        back_up_edited(&p, &backup, &mut copies).unwrap();
        assert!(check_backed_up(&p, &record, "SKILL.md", &copies).is_ok());
        assert!(check_backed_up(&p, &record, "old.md", &copies).is_err());
        std::fs::write(dir.join("SKILL.md"), "saved later").unwrap();
        assert!(check_backed_up(&p, &record, "SKILL.md", &copies).is_err());
        // A read that fails part way is an error, never a short copy.
        struct Broken(bool);
        impl std::io::Read for Broken {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if std::mem::replace(&mut self.0, true) {
                    return Err(std::io::Error::other("broken"));
                }
                buf[0] = b'x';
                Ok(1)
            }
        }
        assert!(copy_hashed(Broken(false), std::io::sink()).is_err());
        // Larger than one chunk: the same hash as in one go.
        let large = vec![b'x'; 200_000];
        let mut copy = Vec::new();
        assert_eq!(
            copy_hashed(&large[..], &mut copy).unwrap(),
            content_hash(&large)
        );
        assert_eq!(copy, large);
        // A second copy never replaces the first.
        assert!(back_up_edited(&p, &backup, &mut Copies::new()).is_err());
        // When a later file fails, the copies already made are still known.
        let p = Planned {
            edited: vec!["SKILL.md".into(), "gone.md".into()],
            ..p
        };
        let second = base.join("second");
        std::fs::create_dir(&second).unwrap();
        let mut copies = Copies::new();
        assert!(back_up_edited(&p, &second, &mut copies).is_err());
        assert_eq!(copies.keys().collect::<Vec<_>>(), ["SKILL.md"]);
        // A file larger than any skill file is an edit, told without
        // reading it: its real hash on record makes no difference.
        let path = dir.join("SKILL.md");
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(MAX_SKILL_FILE_BYTES + 1).unwrap();
        let mut record = record.clone();
        record
            .hashes
            .insert("SKILL.md".into(), file_hash(&path).unwrap());
        assert!(is_edited("keenable", &record, "SKILL.md"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn state_tells_own_outdated_and_foreign_folders_apart() {
        let base = temp_base("skill-state");
        let dir = base.join("keenable");
        assert_eq!(state_of("keenable", &dir, None), State::Missing);
        let record = install_files(&dir, "keenable");
        assert_eq!(state_of("keenable", &dir, Some(&record)), State::UpToDate);
        assert_eq!(
            state_of("keenable", &dir, None),
            State::Foreign { same: true }
        );
        // A file an older version wrote that this one no longer ships.
        std::fs::write(dir.join("old.md"), "x").unwrap();
        let mut with_old = record.clone();
        with_old.files.push("old.md".into());
        assert_eq!(state_of("keenable", &dir, Some(&with_old)), State::Outdated);
        std::fs::write(dir.join("SKILL.md"), "edited").unwrap();
        assert_eq!(state_of("keenable", &dir, Some(&record)), State::Outdated);
        assert_eq!(
            state_of("keenable", &dir, None),
            State::Foreign { same: false }
        );
        // Installed elsewhere than it resolves now.
        let moved = config::SkillRecord {
            real: Some(base.join("elsewhere").join("keenable")),
            ..record.clone()
        };
        assert!(matches!(
            state_of("keenable", &dir, Some(&moved)),
            State::Conflict(_)
        ));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn links_are_conflicts_and_never_followed() {
        use std::os::unix::fs::symlink;
        let base = temp_base("skill-links");
        let dir = base.join("keenable-fetch");
        let record = install_files(&dir, "keenable-fetch");
        let outside = base.join("outside.md");
        std::fs::write(&outside, "theirs").unwrap();
        std::fs::remove_file(dir.join("SKILL.md")).unwrap();
        symlink(&outside, dir.join("SKILL.md")).unwrap();
        assert!(matches!(
            state_of("keenable-fetch", &dir, Some(&record)),
            State::Conflict(_)
        ));
        assert_eq!(link_inside(&dir, "SKILL.md"), Some(dir.join("SKILL.md")));
        assert!(
            !file_matches(&dir.join("SKILL.md"), "theirs"),
            "a link is never read as a file"
        );
        // The folders on the way are plain, so make_parents has nothing to
        // refuse; the file link itself is refused by write_skill (e2e).
        assert!(make_parents(&dir, Path::new("SKILL.md"), false).is_ok());
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "theirs");
        // A whole folder that is a link is someone else's.
        let linked = base.join("keenable-search");
        symlink(&dir, &linked).unwrap();
        assert!(matches!(
            state_of("keenable-search", &linked, None),
            State::Foreign { .. }
        ));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn file_matches_reads_no_more_than_it_needs() {
        let base = temp_base("skill-bounded");
        let big = base.join("big.md");
        std::fs::write(&big, "x".repeat(1 << 20)).unwrap();
        assert!(!file_matches(&big, "x"));
        assert!(file_matches(&big, &"x".repeat(1 << 20)));
        assert!(!file_matches(&base, "x"), "a folder is not a file");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn invalid_records_are_refused_whole() {
        let ok = config::SkillRecord {
            dir: std::env::temp_dir().join(".claude/skills/keenable"),
            real: Some(std::env::temp_dir().join(".claude/skills/keenable")),
            files: vec!["SKILL.md".into()],
            hashes: Default::default(),
        };
        assert_eq!(record_problem(&ok), None);
        let bad_file = config::SkillRecord {
            files: vec!["SKILL.md".into(), "../../x".into()],
            ..ok.clone()
        };
        assert!(record_problem(&bad_file).is_some());
        let no_real = config::SkillRecord {
            real: None,
            ..ok.clone()
        };
        assert!(record_problem(&no_real).is_some());
        let bad_dir = config::SkillRecord {
            dir: std::env::temp_dir().join("work/keenable-cli"),
            ..ok
        };
        assert!(record_problem(&bad_dir).is_some());
    }
}
