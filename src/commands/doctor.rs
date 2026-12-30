//! `keenable doctor`: local and remote health checks in one run, each
//! reported as `{name, status: ok|warn|fail, message, fix?}`.
//!
//! Read-only: it starts, stops and writes nothing (the daemon is only asked
//! for its identity, client configs and the update-check cache are only
//! read). Remote calls go direct with a short timeout, and the stored key is
//! sent only to the API base it was saved for, like search and fetch.

use std::time::{Duration, Instant};

use colored::Colorize;
use serde::Serialize;
use serde_json::{Value, json};

use crate::api::{self, ApiError, exit_code};
use crate::commands::mcp_common::{self, ClientReport, client_reports};
use crate::commands::search::key_override_checked;
use crate::commands::status::{
    KeySource, Resolved, fetch_user, logged_in_line, mask_key, other_base_hint, resolve_key,
};
use crate::config;
use crate::constants::{API_URL_ENV, DEFAULT_API_BASE_URL};
use crate::daemon::{DaemonIdentity, DaemonProbe};
use crate::net::{self, ProxyInfo};
use crate::output::{Output, print_machine};
use crate::{ui, update};

/// Timeout of each remote check: a health check should answer quickly.
const TIMEOUT: Duration = Duration::from_secs(10);

/// The result of one check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Status {
    Ok,
    Warn,
    Fail,
}

/// Which check: its JSON `name` and its label for people.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CheckName {
    CliVersion,
    ApiUrl,
    Certificates,
    Proxy,
    ApiReachable,
    ApiKey,
    Daemon,
    McpClients,
}

impl CheckName {
    /// The check's name for people.
    fn label(self) -> &'static str {
        match self {
            CheckName::CliVersion => "CLI version",
            CheckName::ApiUrl => "API address",
            CheckName::Certificates => "Certificates",
            CheckName::Proxy => "Proxy",
            CheckName::ApiReachable => "API reachable",
            CheckName::ApiKey => "API key",
            CheckName::Daemon => "Daemon",
            CheckName::McpClients => "MCP clients",
        }
    }
}

/// One check: `fix` is the next step, given only when it is not ok.
/// `clients` is the per-client detail of `mcp_clients`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct Check {
    pub name: CheckName,
    pub status: Status,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clients: Option<Vec<ClientReport>>,
    /// `fix` laid out for people when it names a configure command: each is
    /// printed whole on a line of its own (a wrapped line could split a flag
    /// from its command). JSON keeps `fix`.
    #[serde(skip)]
    pub steps: Option<FixSteps>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FixSteps {
    /// "Run", or "Fix or remove <path>, then run".
    pub lead: String,
    pub commands: Vec<String>,
    /// Hand edits, after the commands.
    pub then: Vec<String>,
}

impl Check {
    fn new(name: CheckName, status: Status, message: String, fix: Option<String>) -> Self {
        Check {
            name,
            status,
            message,
            fix,
            clients: None,
            steps: None,
        }
    }

    fn ok(name: CheckName, message: impl Into<String>) -> Self {
        Self::new(name, Status::Ok, message.into(), None)
    }

    fn warn(name: CheckName, message: impl Into<String>, fix: Option<String>) -> Self {
        Self::new(name, Status::Warn, message.into(), fix)
    }

    fn fail(name: CheckName, message: impl Into<String>, fix: Option<String>) -> Self {
        Self::new(name, Status::Fail, message.into(), fix)
    }
}

/// Whether no check failed (warnings don't count).
fn all_ok(checks: &[Check]) -> bool {
    checks.iter().all(|c| c.status != Status::Fail)
}

/// The process exit code: 1 when any check failed, else 0.
pub(crate) fn exit_code_of(checks: &[Check]) -> i32 {
    if all_ok(checks) { 0 } else { 1 }
}

/// The `--json` output: `{"ok": bool, "checks": [...]}`.
pub(crate) fn report_json(checks: &[Check]) -> Value {
    json!({
        "ok": all_ok(checks),
        "checks": checks,
    })
}

// ── The checks (pure parts first, for unit tests) ───────────────────

/// `latest` is the latest released version, or why it is unknown.
/// `update_command` is only called when a newer version is out.
fn cli_version_check(
    current: &str,
    latest: Result<&str, &ApiError>,
    update_command: impl FnOnce() -> String,
) -> Check {
    match latest {
        Ok(latest) if update::is_newer(latest, current) => Check::warn(
            CheckName::CliVersion,
            format!(
                "keenable {current}; a newer version ({}) is available",
                ui::one_line(latest)
            ),
            Some(format!("Run `{}`", update_command())),
        ),
        Ok(_) => Check::ok(
            CheckName::CliVersion,
            format!("keenable {current}, the latest version"),
        ),
        Err(err) => Check::warn(
            CheckName::CliVersion,
            format!(
                "keenable {current}; couldn't check for a newer version: {}",
                err.display()
            ),
            err.hint(false),
        ),
    }
}

/// `resolved` is `api::resolved_api_base()`, `from_env` whether
/// `KEENABLE_API_URL` is set.
fn api_url_check(resolved: Result<&str, &str>, from_env: bool) -> Check {
    match resolved {
        Ok(base) if from_env => {
            Check::ok(CheckName::ApiUrl, format!("{base} (from {API_URL_ENV})"))
        }
        Ok(base) => Check::ok(CheckName::ApiUrl, base),
        Err(msg) => Check::fail(CheckName::ApiUrl, msg, Some(api::invalid_api_base_hint())),
    }
}

const CERT_DIR_HINT: &str =
    "Point SSL_CERT_DIR at a directory of PEM CA certificates, or unset it.";

/// `bad_dirs` is the `SSL_CERT_DIR` entries that can't be read, `trust`
/// where the trusted CAs come from and the non-fatal load problems, or the
/// `Invalid SSL_CERT_FILE` error.
fn certificates_check(
    bad_dirs: &[std::path::PathBuf],
    trust: Result<(Vec<String>, Vec<String>), net::CertFileError>,
) -> Check {
    let (sources, warnings) = match trust {
        Ok(t) => t,
        Err(e) => {
            return Check::fail(
                CheckName::Certificates,
                ApiError::from(e).display(),
                Some(net::CERT_FILE_HINT.into()),
            );
        }
    };
    let trusted = format!("Trusting {}", sources.join("; "));
    if !bad_dirs.is_empty() {
        let dirs: Vec<String> = bad_dirs.iter().map(|d| d.display().to_string()).collect();
        return Check::warn(
            CheckName::Certificates,
            format!(
                "SSL_CERT_DIR {} is not a readable directory. {trusted}",
                dirs.join(", ")
            ),
            Some(CERT_DIR_HINT.into()),
        );
    }
    if !warnings.is_empty() {
        return Check::warn(
            CheckName::Certificates,
            format!("{trusted}. {}", warnings.join("; ")),
            None,
        );
    }
    Check::ok(CheckName::Certificates, trusted)
}

/// `proxy` is the proxy requests to the API go through (password masked),
/// `unusable` the proxy variables that are set but skipped.
fn proxy_check(proxy: Option<&ProxyInfo>, unusable: &[&str]) -> Check {
    let in_use = match proxy {
        Some(p) => format!("{} (from {})", p.url, p.source),
        None => "None (direct connection)".to_string(),
    };
    if unusable.is_empty() {
        return Check::ok(CheckName::Proxy, in_use);
    }
    let (names, verb) = match unusable {
        [one] => (one.to_string(), "is"),
        many => (many.join(", "), "are"),
    };
    Check::warn(
        CheckName::Proxy,
        format!("{names} {verb} set but not a valid URL, so ignored. In use: {in_use}"),
        Some("Set it to a URL such as http://proxy.example.com:8080, or unset it.".into()),
    )
}

/// What the keyless `GET /v1/billing` came back with: Ok on any 2xx.
fn api_reachable_check(
    base: &str,
    ms: u128,
    outcome: Result<(), ApiError>,
    overridden: bool,
) -> Check {
    let err = match outcome {
        Ok(()) => {
            return Check::ok(
                CheckName::ApiReachable,
                format!("{base} answered in {ms} ms"),
            );
        }
        Err(err) => err,
    };
    if err.status == 0 {
        // Transport failure, or a client that couldn't be built.
        let cause = err
            .cause()
            .map(|c| format!(" ({})", ui::one_line(&c)))
            .unwrap_or_default();
        return Check::fail(
            CheckName::ApiReachable,
            format!("Couldn't reach {base}: {}{cause}", err.display()),
            err.hint(false),
        );
    }
    if err.status >= 500 || err.exit_code() == exit_code::SERVER {
        return Check::fail(
            CheckName::ApiReachable,
            format!("{base} answered with a server error: {}", err.display()),
            Some("The API is having trouble; retry later.".into()),
        );
    }
    if err.status == 429 {
        return Check::warn(
            CheckName::ApiReachable,
            format!(
                "{base} is reachable but rate limited the check: {}",
                err.display()
            ),
            err.hint(false),
        );
    }
    let fix = if overridden {
        Some(format!(
            "Check that {API_URL_ENV} points at the Keenable API."
        ))
    } else {
        err.hint(false)
    };
    Check::warn(
        CheckName::ApiReachable,
        format!("{base} answered {}: {}", err.status, err.display()),
        fix,
    )
}

const LOGIN_FIX: &str = "Run `keenable login`";

/// The key check once the key was sent: `result` is `status::fetch_user`
/// (any copy of the key in it already masked).
fn api_key_check_of(key: &str, source: KeySource, result: Result<Value, ApiError>) -> Check {
    let which = format!("{} from {}", mask_key(key), source.shown());
    match result {
        Ok(user) => Check::ok(
            CheckName::ApiKey,
            format!("{} (key {which})", logged_in_line(&user)),
        ),
        Err(err) if err.exit_code() == exit_code::AUTH => {
            let fix = match source {
                KeySource::Config => format!("{LOGIN_FIX} to save a working key."),
                KeySource::Flag => {
                    "Pass a valid key to --api-key, or run `keenable login`.".to_string()
                }
                KeySource::Env => {
                    "Set KEENABLE_API_KEY to a valid key, or unset it and run `keenable login`."
                        .to_string()
                }
            };
            Check::fail(
                CheckName::ApiKey,
                format!("The key {which} was rejected: {}", err.display()),
                Some(fix),
            )
        }
        Err(err) => Check::warn(
            CheckName::ApiKey,
            format!("Couldn't check the key {which}: {}", err.display()),
            err.hint(true),
        ),
    }
}

/// The key check when no key is sent: none at all (`saved_for` empty), or
/// keys saved only for other API bases (never sent here; the bases come
/// from `config::bases_with_keys_other_than`, which never lists one with a
/// password in it).
fn api_key_check_unsent(base: &str, saved_for: &[String]) -> Check {
    if saved_for.is_empty() {
        return Check::warn(
            CheckName::ApiKey,
            "No API key: search and fetch use the free tier (IP-based rate limits)",
            Some(format!("{LOGIN_FIX} for higher limits.")),
        );
    }
    Check::warn(
        CheckName::ApiKey,
        format!(
            "API keys are saved for {} only, and are not sent to {base}",
            saved_for.join(", ")
        ),
        Some(other_base_hint(base)),
    )
}

/// The key check when the key can't be worked out: a blank `--api-key`, or
/// a config that can't be read.
fn api_key_check_unresolved(err: &ApiError) -> Check {
    Check::fail(CheckName::ApiKey, err.display(), err.hint(false))
}

fn pid_shown(pid: Option<u32>) -> String {
    pid.map(|p| format!(" (pid {p})")).unwrap_or_default()
}

const DAEMON_REPLACED: &str = "Nothing to do: the next search or fetch replaces it.";

fn daemon_check(probe: DaemonProbe, current: &DaemonIdentity) -> Check {
    match probe {
        DaemonProbe::Unsupported(why) => Check::ok(CheckName::Daemon, format!("Not used: {why}")),
        DaemonProbe::NotRunning => Check::ok(
            CheckName::Daemon,
            "Not running; the next search or fetch starts it",
        ),
        DaemonProbe::StaleSocket => Check::ok(
            CheckName::Daemon,
            "Not running (a socket file is left over; the next search or fetch cleans it up and starts a new daemon)",
        ),
        // The pid comes from the pid file, which can be stale: shown, but
        // never put in a `kill` command.
        DaemonProbe::Unresponsive { pid } => Check::warn(
            CheckName::Daemon,
            format!("Running{} but not answering", pid_shown(pid)),
            Some(
                "Stop the `keenable daemon` process; the next search or fetch starts a new one."
                    .into(),
            ),
        ),
        DaemonProbe::Running {
            pid,
            identity: Some(identity),
        } if identity == *current => Check::ok(
            CheckName::Daemon,
            format!(
                "Running{}, same version and build as this binary",
                pid_shown(pid)
            ),
        ),
        DaemonProbe::Running { pid, identity } => {
            let from = match identity {
                Some(id) if id.cli_version != current.cli_version => {
                    format!("from keenable {}", ui::one_line(&id.cli_version))
                }
                Some(_) => "from another build of this version".to_string(),
                None => "from an older keenable".to_string(),
            };
            Check::warn(
                CheckName::Daemon,
                format!("Running{} {from}, not this binary", pid_shown(pid)),
                Some(DAEMON_REPLACED.into()),
            )
        }
    }
}

fn mcp_clients_check(clients: Vec<ClientReport>) -> Check {
    if clients.is_empty() {
        let mut check = Check::ok(CheckName::McpClients, "No supported clients detected");
        check.clients = Some(clients);
        return check;
    }
    let names = |pick: &dyn Fn(&ClientReport) -> bool| -> Vec<&str> {
        clients.iter().filter(|c| pick(c)).map(|c| c.name).collect()
    };
    let is_fine = |c: &ClientReport| c.configured && c.issues.is_empty();
    let fine = names(&is_fine);
    let issues = names(&|c| !c.issues.is_empty());
    let unconfigured = names(&|c| !c.configured && c.issues.is_empty());
    let mut parts = Vec::new();
    if !fine.is_empty() {
        parts.push(format!("Configured: {}", fine.join(", ")));
    }
    if !issues.is_empty() {
        parts.push(format!("with issues: {}", issues.join(", ")));
    }
    if !unconfigured.is_empty() {
        parts.push(format!("not configured: {}", unconfigured.join(", ")));
    }
    let mut message = parts.join("; ");
    if let Some(first) = message.get_mut(0..1) {
        first.make_ascii_uppercase();
    }
    // Clients configure-mcp would change: not for a hand edit (another
    // server's Cursor entry) or another search MCP alone.
    let needs_work: Vec<&ClientReport> = clients
        .iter()
        .filter(|c| (!c.configured && !c.relocated) || c.needs_configure || c.unreadable.is_some())
        .collect();
    // Each command keeps the client's recorded --keep-builtin-tools, and
    // --all is offered only when no detected client keeps its tools (it
    // reconfigures every detected client).
    let needs: Vec<(&str, bool)> = needs_work
        .iter()
        .map(|c| (c.flag, c.keeps_builtin_tools))
        .collect();
    let any_keeps = clients.iter().any(|c| c.keeps_builtin_tools);
    let commands = mcp_common::configure_commands(&needs, any_keeps);
    let configure = (!commands.is_empty()).then(|| {
        commands
            .iter()
            .map(|c| format!("`{c}`"))
            .collect::<Vec<_>>()
            .join(" and ")
    });
    // configure-mcp refuses to rewrite a file it can't parse: that comes
    // first.
    let broken: Vec<String> = needs_work
        .iter()
        .filter_map(|c| c.unreadable.as_ref())
        .map(|path| path.display().to_string())
        .collect();
    let lead = match broken.as_slice() {
        [] => "Run".to_string(),
        paths => format!("Fix or remove {}, then run", paths.join(", ")),
    };
    let hand: Vec<String> = clients.iter().filter_map(|c| c.hand_fix.clone()).collect();
    let mut fixes: Vec<String> = configure
        .map(|configure| format!("{lead} {configure}"))
        .into_iter()
        .collect();
    fixes.extend(hand.iter().cloned());
    let fix = (!fixes.is_empty()).then(|| fixes.join(". "));
    let mut check = if clients.iter().all(is_fine) {
        Check::ok(CheckName::McpClients, message)
    } else {
        Check::warn(CheckName::McpClients, message, fix)
    };
    if !commands.is_empty() && check.fix.is_some() {
        check.steps = Some(FixSteps {
            lead,
            commands,
            then: hand,
        });
    }
    check.clients = Some(clients);
    check
}

fn skipped(name: CheckName, why: &str) -> Check {
    Check::warn(name, format!("Skipped: {why}"), None)
}

// ── Running the checks ──────────────────────────────────────────────

/// `GET /v1/billing` without a key: free, answers without an account, and
/// shows the API is reachable through this network setup.
async fn probe_api(base: &str) -> (u128, Result<(), ApiError>) {
    let started = Instant::now();
    let client = match api::bare_client() {
        Ok(c) => c,
        Err(e) => return (0, Err(ApiError::from(e))),
    };
    let sent = api::get_at(&client, base, "/v1/billing", TIMEOUT).await;
    let ms = started.elapsed().as_millis();
    let outcome = match sent {
        Err(e) => Err(*e),
        Ok(resp) if resp.status().is_success() => Ok(()),
        Ok(resp) => api::handle_response(resp).await.map(drop).map_err(|e| *e),
    };
    (ms, outcome)
}

async fn api_key_check(base: &str, resolved: Resolved) -> Check {
    match resolved {
        Resolved::Key { key, source } => {
            let result = match api::api_key_client(&key) {
                Ok(client) => fetch_user(&client, base, &key).await.map_err(|e| *e),
                Err(e) => Err(ApiError::from(e)),
            };
            api_key_check_of(&key, source, result)
        }
        Resolved::Keyless => api_key_check_unsent(base, &[]),
        Resolved::OtherBase { saved_for } => api_key_check_unsent(base, &saved_for),
    }
}

fn env_set(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| !v.to_string_lossy().trim().is_empty())
}

/// Run `keenable doctor`.
pub async fn doctor(json: bool, api_key: Option<&str>) {
    let output = if json { Output::Json } else { Output::Pretty };
    // A blank --api-key is a failed api_key check, not an early exit.
    let override_key = key_override_checked(api_key, output);
    if !json {
        ui::header("keenable doctor");
    }

    let resolved_base = api::resolved_api_base();
    let has_home = config::home_dir().is_some();
    let no_home = format!("{}. {}", config::NO_HOME, config::NO_HOME_HINT);

    let from_env = env_set(API_URL_ENV);
    let api_url = api_url_check(resolved_base, from_env);
    let certificates = certificates_check(&net::unusable_cert_dirs(), net::trust_summary());
    let proxy_target = resolved_base.unwrap_or(DEFAULT_API_BASE_URL);
    let proxy = proxy_check(
        net::proxy_for(proxy_target).as_ref(),
        &net::unusable_proxy_vars(proxy_target, |n| std::env::var(n).ok()),
    );

    // The local checks block (a socket, file reads): run them on blocking
    // threads alongside the remote ones.
    let latest = update::latest_version_readonly();
    let mcp_clients = async {
        if !has_home {
            return Check::warn(CheckName::McpClients, no_home.clone(), None);
        }
        let reports = tokio::task::spawn_blocking(|| {
            client_reports(config::api_key_for(DEFAULT_API_BASE_URL).as_deref())
        });
        mcp_clients_check(reports.await.expect("client config scan panicked"))
    };
    let (latest, reachable, key, daemon, mcp_clients) = match resolved_base {
        Ok(base) => {
            let resolved = override_key
                .and_then(|key| resolve_key(api_key.is_some(), key, base).map(|(r, _)| r));
            let key_check = async {
                match resolved {
                    Ok(resolved) => api_key_check(base, resolved).await,
                    Err(err) if err.error == config::NO_HOME => {
                        Check::warn(CheckName::ApiKey, no_home.clone(), None)
                    }
                    Err(err) => api_key_check_unresolved(&err),
                }
            };
            let reach = async {
                let (ms, outcome) = probe_api(base).await;
                api_reachable_check(base, ms, outcome, from_env)
            };
            let daemon = async {
                if !has_home {
                    return Check::warn(CheckName::Daemon, no_home.clone(), None);
                }
                let probe = tokio::task::spawn_blocking(crate::daemon::probe_daemon);
                daemon_check(
                    probe.await.expect("daemon probe panicked"),
                    &DaemonIdentity::current(),
                )
            };
            tokio::join!(latest, reach, key_check, daemon, mcp_clients)
        }
        Err(_) => {
            let why = format!("{API_URL_ENV} is invalid");
            let (latest, mcp_clients) = tokio::join!(latest, mcp_clients);
            (
                latest,
                skipped(CheckName::ApiReachable, &why),
                skipped(CheckName::ApiKey, &why),
                skipped(CheckName::Daemon, &why),
                mcp_clients,
            )
        }
    };

    let checks = vec![
        cli_version_check(
            update::current_version(),
            latest.as_deref().map_err(|e| &**e),
            // The command that works for this install, as `update --check`
            // picks it. Loading the installer receipt builds a reqwest
            // client that panics on an unusable SSL_CERT_FILE: then the
            // receipt can't be checked, so the reinstall command that works
            // for any install (brew, else the installer one-liner).
            || match net::trust_summary() {
                Ok(_) => crate::commands::update_cmd::install_method().update_command(),
                Err(_) => update::install_hint(),
            },
        ),
        api_url,
        certificates,
        proxy,
        reachable,
        key,
        daemon,
        mcp_clients,
    ];

    if json {
        print_machine(&report_json(&checks), output);
    } else {
        print_human(&checks);
    }
    std::process::exit(exit_code_of(&checks));
}

fn print_human(checks: &[Check]) {
    for check in checks {
        let line = format!("{}: {}", check.name.label(), ui::printable(&check.message));
        match check.status {
            Status::Ok => ui::success(&line),
            Status::Warn => ui::warning(&line),
            Status::Fail => ui::error(&line),
        }
        for client in check.clients.iter().flatten() {
            if !client.issues.is_empty() {
                // Issues quote entry names from the client's config file.
                let issues = ui::one_line(&client.issues.join("; "));
                ui::sub_warning(&format!("{}: {issues}", client.name));
            } else if client.configured && client.builtin_tools_kept {
                ui::sub_success(&format!(
                    "{}: built-in search tools kept on (--keep-builtin-tools)",
                    client.name
                ));
            } else if client.configured {
                ui::sub_success(client.name);
            } else {
                ui::sub_info(&format!(
                    "{}: not configured ({})",
                    client.name,
                    format!("keenable configure-mcp --{}", client.flag).cyan()
                ));
            }
        }
        if let Some(steps) = &check.steps {
            ui::sub_info(&format!("Fix: {}:", steps.lead));
            for command in &steps.commands {
                // Never wrapped, so it can be copied whole.
                eprintln!("          {}", ui::one_line(command).cyan());
            }
            for edit in &steps.then {
                ui::sub_info(&format!("Then: {edit}"));
            }
        } else if let Some(fix) = &check.fix {
            ui::sub_info(&format!("Fix: {}", ui::color_commands(fix)));
        }
    }
    let failed = checks.iter().filter(|c| c.status == Status::Fail).count();
    let warned = checks.iter().filter(|c| c.status == Status::Warn).count();
    let plural = |n: usize, word: &str| format!("{n} {word}{}", if n == 1 { "" } else { "s" });
    eprintln!();
    match (failed, warned) {
        (0, 0) => ui::success("All checks passed"),
        (0, w) => ui::warning(&format!("No failures, {}", plural(w, "warning"))),
        (f, 0) => ui::error(&format!("{} failed", plural(f, "check"))),
        (f, w) => ui::error(&format!(
            "{} failed, {}",
            plural(f, "check"),
            plural(w, "warning")
        )),
    }
    eprintln!();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(name: CheckName, status: Status) -> Check {
        Check::new(name, status, "m".into(), None)
    }

    #[test]
    fn any_failure_exits_1_and_warnings_do_not() {
        let ok = [
            check(CheckName::CliVersion, Status::Ok),
            check(CheckName::ApiUrl, Status::Ok),
        ];
        assert_eq!(exit_code_of(&ok), 0);
        let warned = [
            check(CheckName::CliVersion, Status::Ok),
            check(CheckName::ApiUrl, Status::Warn),
        ];
        assert_eq!(exit_code_of(&warned), 0);
        let failed = [
            check(CheckName::CliVersion, Status::Warn),
            check(CheckName::ApiUrl, Status::Fail),
            check(CheckName::Proxy, Status::Ok),
        ];
        assert_eq!(exit_code_of(&failed), 1);
        assert_eq!(exit_code_of(&[]), 0);
    }

    #[test]
    fn json_has_ok_and_the_checks_in_order() {
        let checks = vec![
            Check::ok(CheckName::CliVersion, "keenable 1.2.3"),
            Check::warn(
                CheckName::ApiKey,
                "No API key",
                Some("Run `keenable login`".into()),
            ),
            Check::fail(CheckName::ApiReachable, "Couldn't reach", None),
        ];
        assert_eq!(
            report_json(&checks),
            json!({
                "ok": false,
                "checks": [
                    {"name": "cli_version", "status": "ok", "message": "keenable 1.2.3"},
                    {"name": "api_key", "status": "warn", "message": "No API key", "fix": "Run `keenable login`"},
                    {"name": "api_reachable", "status": "fail", "message": "Couldn't reach"},
                ]
            })
        );
        assert_eq!(report_json(&checks[..2])["ok"], true);
        // Keys in a fixed order: name, status, message, fix.
        let first = &report_json(&checks)["checks"][1];
        let keys: Vec<&String> = first.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["name", "status", "message", "fix"]);
    }

    #[test]
    fn mcp_clients_carry_their_details() {
        let clients = vec![
            ClientReport {
                name: "Grok Build",
                flag: "cursor",
                configured: true,
                issues: vec![],
                ..Default::default()
            },
            ClientReport {
                name: "Codex",
                flag: "codex",
                configured: false,
                issues: vec![],
                ..Default::default()
            },
        ];
        let c = mcp_clients_check(clients);
        assert_eq!(c.status, Status::Warn);
        assert_eq!(c.message, "Configured: Grok Build; not configured: Codex");
        assert_eq!(
            c.fix.as_deref(),
            Some("Run `keenable configure-mcp --codex`")
        );
        let v = serde_json::to_value(&c).unwrap();
        assert_eq!(
            v["clients"],
            json!([
                {"name": "Grok Build", "flag": "cursor", "configured": true, "issues": []},
                {"name": "Codex", "flag": "codex", "configured": false, "issues": []},
            ])
        );

        let none = mcp_clients_check(vec![]);
        assert_eq!(none.status, Status::Ok);
        assert_eq!(none.message, "No supported clients detected");
        assert_eq!(serde_json::to_value(&none).unwrap()["clients"], json!([]));

        let issues = mcp_clients_check(vec![
            ClientReport {
                name: "Claude Code",
                flag: "claude-code",
                configured: true,
                issues: vec!["Different API key configured".into()],
                needs_configure: true,
                ..Default::default()
            },
            ClientReport {
                name: "Grok Build",
                flag: "cursor",
                configured: false,
                issues: vec![],
                ..Default::default()
            },
        ]);
        assert_eq!(issues.status, Status::Warn);
        assert_eq!(
            issues.message,
            "With issues: Claude Code; not configured: Grok Build"
        );
        assert_eq!(
            issues.fix.as_deref(),
            Some("Run `keenable configure-mcp --all`")
        );

        let fine = mcp_clients_check(vec![ClientReport {
            name: "Grok Build",
            flag: "cursor",
            configured: true,
            issues: vec![],
            ..Default::default()
        }]);
        assert_eq!((fine.status, fine.fix), (Status::Ok, None));

        // configure-mcp won't rewrite a file it can't parse: fix it first.
        let broken = mcp_clients_check(vec![ClientReport {
            name: "Codex",
            flag: "codex",
            configured: false,
            issues: vec!["Can't read /h/.codex/config.toml: invalid TOML at line 2: x".into()],
            unreadable: Some("/h/.codex/config.toml".into()),
            ..Default::default()
        }]);
        assert_eq!(
            broken.fix.as_deref(),
            Some("Fix or remove /h/.codex/config.toml, then run `keenable configure-mcp --codex`")
        );
        let v = serde_json::to_value(&broken).unwrap();
        assert!(v["clients"][0].get("unreadable").is_none(), "{v}");
    }

    #[test]
    fn mcp_clients_fix_keeps_the_recorded_choice_and_names_hand_edits() {
        let keep = |flag: &'static str, keeps: bool| ClientReport {
            name: flag,
            flag,
            configured: true,
            issues: vec!["Transport type missing".into()],
            keeps_builtin_tools: keeps,
            needs_configure: true,
            ..Default::default()
        };
        let one = mcp_clients_check(vec![keep("claude-code", true)]);
        assert_eq!(
            one.fix.as_deref(),
            Some("Run `keenable configure-mcp --claude-code --keep-builtin-tools`")
        );
        let mixed = mcp_clients_check(vec![keep("claude-code", true), keep("cursor", false)]);
        assert_eq!(
            mixed.fix.as_deref(),
            Some(
                "Run `keenable configure-mcp --claude-code --keep-builtin-tools` and `keenable configure-mcp --cursor`"
            )
        );
        // For people, each command whole on a line of its own.
        assert_eq!(
            mixed.steps.map(|s| (s.lead, s.commands)),
            Some((
                "Run".to_string(),
                vec![
                    "keenable configure-mcp --claude-code --keep-builtin-tools".to_string(),
                    "keenable configure-mcp --cursor".to_string()
                ]
            ))
        );
        assert_eq!(
            one.steps.map(|s| s.commands),
            Some(vec![
                "keenable configure-mcp --claude-code --keep-builtin-tools".to_string()
            ])
        );
        // A healthy client keeping its tools rules out --all.
        let healthy_keeps = mcp_clients_check(vec![
            ClientReport {
                name: "Claude Code",
                flag: "claude-code",
                configured: true,
                keeps_builtin_tools: true,
                builtin_tools_kept: true,
                ..Default::default()
            },
            keep("cursor", false),
            keep("codex", false),
        ]);
        assert_eq!(
            healthy_keeps.fix.as_deref(),
            Some("Run `keenable configure-mcp --cursor` and `keenable configure-mcp --codex`")
        );
        let neither = mcp_clients_check(vec![keep("claude-code", false), keep("cursor", false)]);
        assert_eq!(
            neither.fix.as_deref(),
            Some("Run `keenable configure-mcp --all`")
        );

        // Another server's Cursor entry: a hand edit, not configure-mcp.
        let sibling = mcp_clients_check(vec![ClientReport {
            name: "Grok Build",
            flag: "cursor",
            configured: true,
            issues: vec!["Grok Build loads no server from this file …".into()],
            hand_fix: Some("In /h/.cursor/mcp.json, set \"type\" on other to \"http\"".into()),
            ..Default::default()
        }]);
        assert_eq!(sibling.status, Status::Warn);
        assert_eq!(
            sibling.fix.as_deref(),
            Some("In /h/.cursor/mcp.json, set \"type\" on other to \"http\"")
        );
        let v = serde_json::to_value(&sibling).unwrap();
        assert!(v["clients"][0].get("hand_fix").is_none(), "{v}");

        // Another search MCP is only reported: a warning with no command.
        let advisory = mcp_clients_check(vec![ClientReport {
            name: "Grok Build",
            flag: "cursor",
            configured: true,
            issues: vec!["Conflicting search MCP: tavily".into()],
            ..Default::default()
        }]);
        assert_eq!((advisory.status, advisory.fix), (Status::Warn, None));
    }

    #[test]
    fn other_checks_omit_clients() {
        let v = serde_json::to_value(Check::ok(CheckName::Proxy, "None")).unwrap();
        assert!(v.get("clients").is_none() && v.get("fix").is_none(), "{v}");
    }

    #[test]
    fn cli_version_warns_with_the_update_hint() {
        let c = cli_version_check("1.0.0", Ok("1.0.0"), || "keenable update".to_string());
        assert_eq!(
            (c.status, c.message.as_str()),
            (Status::Ok, "keenable 1.0.0, the latest version")
        );
        let c = cli_version_check("1.0.0", Ok("1.1.0"), || "keenable update".to_string());
        assert_eq!(c.status, Status::Warn);
        assert!(c.message.contains("1.1.0"), "{}", c.message);
        assert_eq!(c.fix.as_deref(), Some("Run `keenable update`"));
        // Unknown is not "up to date".
        let blocked = ApiError {
            error: "Couldn't get the latest version from GitHub".into(),
            transport_hint: Some("Retry later.".into()),
            transport: true,
            ..Default::default()
        };
        let c = cli_version_check("1.0.0", Err(&blocked), || "keenable update".to_string());
        assert_eq!(c.status, Status::Warn);
        assert!(
            c.message
                .starts_with("keenable 1.0.0; couldn't check for a newer version"),
            "{}",
            c.message
        );
    }

    #[test]
    fn api_url_fails_with_the_existing_message_and_fix() {
        let c = api_url_check(Ok("https://api.keenable.ai"), false);
        assert_eq!(
            (c.status, c.message.as_str()),
            (Status::Ok, "https://api.keenable.ai")
        );
        let c = api_url_check(Ok("http://127.0.0.1:8080"), true);
        assert_eq!(c.message, "http://127.0.0.1:8080 (from KEENABLE_API_URL)");
        let c = api_url_check(Err("KEENABLE_API_URL must be an https:// URL"), true);
        assert_eq!(c.status, Status::Fail);
        assert_eq!(c.message, "KEENABLE_API_URL must be an https:// URL");
        assert_eq!(c.fix, Some(api::invalid_api_base_hint()));
    }

    #[test]
    fn certificates_fail_on_a_bad_file_and_warn_on_a_bad_dir() {
        let bad = net::CertFileError {
            path: "/tmp/x.pem".into(),
            reason: "no certificates found".into(),
        };
        let c = certificates_check(&[], Err(bad));
        assert_eq!(c.status, Status::Fail);
        assert_eq!(
            c.message,
            "Invalid SSL_CERT_FILE: /tmp/x.pem: no certificates found"
        );
        assert_eq!(c.fix.as_deref(), Some(net::CERT_FILE_HINT));

        let sources = || vec!["bundled Mozilla roots".to_string()];
        let c = certificates_check(&["/nope".into()], Ok((sources(), vec![])));
        assert_eq!(c.status, Status::Warn);
        assert!(
            c.message
                .starts_with("SSL_CERT_DIR /nope is not a readable directory")
        );
        assert_eq!(c.fix.as_deref(), Some(CERT_DIR_HINT));

        let c = certificates_check(&[], Ok((sources(), vec!["Couldn't load x".into()])));
        assert_eq!(c.status, Status::Warn);
        let c = certificates_check(&[], Ok((sources(), vec![])));
        assert_eq!(
            (c.status, c.message.as_str()),
            (Status::Ok, "Trusting bundled Mozilla roots")
        );
    }

    #[test]
    fn proxy_never_shows_a_value_it_skipped() {
        let c = proxy_check(None, &[]);
        assert_eq!(
            (c.status, c.message.as_str()),
            (Status::Ok, "None (direct connection)")
        );
        let p = ProxyInfo {
            url: "http://user:***@proxy:8080/".into(),
            source: "HTTPS_PROXY".into(),
        };
        let c = proxy_check(Some(&p), &[]);
        assert_eq!(c.message, "http://user:***@proxy:8080/ (from HTTPS_PROXY)");
        let c = proxy_check(None, &["HTTPS_PROXY"]);
        assert_eq!(c.status, Status::Warn);
        assert!(
            c.message
                .starts_with("HTTPS_PROXY is set but not a valid URL")
        );
        assert!(c.fix.is_some());
    }

    #[test]
    fn unusable_proxy_vars_lists_names_only() {
        const B: &str = "https://api.keenable.ai";
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |n: &str| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == n)
                    .map(|(_, v)| v.to_string())
            }
        };
        assert!(net::unusable_proxy_vars(B, env(&[("HTTPS_PROXY", "http://p:8080")])).is_empty());
        assert_eq!(
            net::unusable_proxy_vars(B, env(&[("HTTPS_PROXY", "http://a b"), ("all_proxy", "")])),
            ["HTTPS_PROXY"]
        );
    }

    #[test]
    fn reachability_by_outcome() {
        let base = "https://api.keenable.ai";
        let c = api_reachable_check(base, 87, Ok(()), false);
        assert_eq!(
            (c.status, c.message.as_str()),
            (Status::Ok, "https://api.keenable.ai answered in 87 ms")
        );

        let transport = ApiError {
            error: "Request failed".into(),
            message: Some("error sending request".into()),
            chain: vec!["error sending request".into(), "connection refused".into()],
            transport_hint: Some("Couldn't connect".into()),
            transport: true,
            ..Default::default()
        };
        let c = api_reachable_check(base, 3, Err(transport), false);
        assert_eq!(c.status, Status::Fail);
        assert_eq!(
            c.message,
            "Couldn't reach https://api.keenable.ai: Request failed: error sending request (connection refused)"
        );
        assert_eq!(c.fix.as_deref(), Some("Couldn't connect"));

        let server = ApiError {
            status: 503,
            error: "Unavailable".into(),
            ..Default::default()
        };
        assert_eq!(
            api_reachable_check(base, 5, Err(server), false).status,
            Status::Fail
        );
        let limited = ApiError {
            status: 429,
            error: "Too many requests".into(),
            ..Default::default()
        };
        assert_eq!(
            api_reachable_check(base, 5, Err(limited), false).status,
            Status::Warn
        );
        let missing = ApiError {
            status: 404,
            error: "Not found".into(),
            ..Default::default()
        };
        let c = api_reachable_check("http://127.0.0.1:9", 5, Err(missing), true);
        assert_eq!(c.status, Status::Warn);
        assert!(c.fix.unwrap().contains("KEENABLE_API_URL"));
    }

    fn user() -> Value {
        json!({"email": "dev@example.com", "org_id": "org_1", "org_name": "Example Inc"})
    }

    #[test]
    fn api_key_by_answer() {
        let key = "keen_abcdefghijklmnopwxyz";
        let c = api_key_check_of(key, KeySource::Env, Ok(user()));
        assert_eq!(c.status, Status::Ok);
        assert_eq!(
            c.message,
            "Logged in to Example Inc as dev@example.com (key keen_…wxyz from KEENABLE_API_KEY)"
        );
        let rejected = || ApiError {
            status: 401,
            error: "Invalid API key".into(),
            ..Default::default()
        };
        for source in [KeySource::Config, KeySource::Flag, KeySource::Env] {
            let c = api_key_check_of(key, source, Err(rejected()));
            assert_eq!(c.status, Status::Fail);
            assert!(c.fix.unwrap().contains("keenable login"));
            assert!(!c.message.contains("abcdefghijklmnop"));
        }
        let down = ApiError {
            status: 503,
            error: "Unavailable".into(),
            ..Default::default()
        };
        assert_eq!(
            api_key_check_of(key, KeySource::Flag, Err(down)).status,
            Status::Warn
        );
    }

    #[test]
    fn api_key_unsent_cases() {
        let c = api_key_check_unsent("https://api.keenable.ai", &[]);
        assert_eq!(c.status, Status::Warn);
        assert!(c.message.contains("free tier"));
        assert!(c.fix.unwrap().contains("keenable login"));
        let c = api_key_check_unsent("https://api.keenable.ai", &["http://127.0.0.1:9".into()]);
        assert_eq!(c.status, Status::Warn);
        assert_eq!(
            c.message,
            "API keys are saved for http://127.0.0.1:9 only, and are not sent to https://api.keenable.ai"
        );
        assert!(c.fix.unwrap().contains("keenable login"));
    }

    fn identity(version: &str, build: &str) -> DaemonIdentity {
        DaemonIdentity {
            api_base: "https://api.keenable.ai".into(),
            cli_version: version.into(),
            build: build.into(),
        }
    }

    #[test]
    fn daemon_by_probe() {
        let me = identity("1.0.0", "10-20");
        let status = |probe| daemon_check(probe, &me).status;
        assert_eq!(status(DaemonProbe::NotRunning), Status::Ok);
        assert_eq!(status(DaemonProbe::StaleSocket), Status::Ok);
        assert_eq!(status(DaemonProbe::Unsupported("x")), Status::Ok);
        let c = daemon_check(
            DaemonProbe::Running {
                pid: Some(42),
                identity: Some(me.clone()),
            },
            &me,
        );
        assert_eq!(
            (c.status, c.message.as_str()),
            (
                Status::Ok,
                "Running (pid 42), same version and build as this binary"
            )
        );
        let c = daemon_check(
            DaemonProbe::Running {
                pid: Some(42),
                identity: Some(identity("0.9.0", "1-2")),
            },
            &me,
        );
        assert_eq!(c.status, Status::Warn);
        assert_eq!(
            c.message,
            "Running (pid 42) from keenable 0.9.0, not this binary"
        );
        assert_eq!(c.fix.as_deref(), Some(DAEMON_REPLACED));
        let c = daemon_check(
            DaemonProbe::Running {
                pid: None,
                identity: Some(identity("1.0.0", "other")),
            },
            &me,
        );
        assert_eq!(
            c.message,
            "Running from another build of this version, not this binary"
        );
        let c = daemon_check(
            DaemonProbe::Running {
                pid: None,
                identity: None,
            },
            &me,
        );
        assert_eq!(c.status, Status::Warn);
        let c = daemon_check(DaemonProbe::Unresponsive { pid: Some(7) }, &me);
        assert_eq!(c.status, Status::Warn);
        // The pid file can be stale: never a `kill <pid>` fix.
        assert!(!c.fix.unwrap().contains("kill"));
    }

    #[test]
    fn fixes_color_only_the_commands() {
        let shown = ui::color_commands("Run `keenable login` now");
        assert!(!shown.contains('`'), "{shown}");
        assert!(
            shown.starts_with("Run ") && shown.ends_with(" now"),
            "{shown}"
        );
        assert!(shown.contains("keenable login"), "{shown}");
    }
}
