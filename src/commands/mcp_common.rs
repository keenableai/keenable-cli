//! Shared configure/reset logic for the Keenable MCP product.

use colored::Colorize;
use dialoguer::Select;
use serde_json::{Value, json};
use std::fs;
use std::io::IsTerminal;

use crate::api::{KeyCheck, validate_api_key_at};
use crate::config;
use crate::constants::DEFAULT_API_BASE_URL;
use crate::env;
use crate::ui;

use std::path::{Path, PathBuf};

use super::change_log;
use super::ide::*;

/// Path to Claude Code's user-level settings file.
fn claude_code_settings_path() -> Option<PathBuf> {
    crate::config::home_dir().map(|h| h.join(".claude/settings.json"))
}

// ── Product definition ──────────────────────────────────────────────

/// Entry name in IDE config.
const ENTRY_NAME: &str = "keenable";
/// Human-readable name shown in output.
const DISPLAY_NAME: &str = "Keenable MCP";
/// CLI command names, used in hints.
const CONFIGURE_CMD: &str = "configure-mcp";
const RESET_CMD: &str = "reset";

/// Client-specific recommendations shown after configure.
fn show_recommendations(ide: &IDEDef) {
    if ide.flag == "cursor" {
        ui::sub_hint(
            "We recommend disabling standard search & fetch tools in Grok Build Settings → Tools",
        );
        ui::sub_hint("We recommend setting a custom rule to use Keenable search");
    }
}

// ── Product status ──────────────────────────────────────────────────

pub struct ProductStatus {
    pub has_entry: bool,
    pub wrong_api_key: bool,
    /// Entry exists without API key but user now has one configured.
    pub missing_api_key: bool,
    /// Entry has an API key but no key is stored locally — re-running
    /// configure would strip it.
    pub entry_key_without_login: bool,
    pub uses_legacy_npx: bool,
    /// An entry whose URL differs from the one configure would write now
    /// for its key (keyless Codex moved from /mcp to /mcp-public), or that
    /// has none.
    pub outdated_url: bool,
    /// An entry whose `type` differs from the one configure writes now
    /// (Cursor entries written by CLI 0.14.0 and earlier carry `"streamable-http"`,
    /// which cursor-agent ignores, so it loads no server).
    pub outdated_transport: Option<String>,
    /// Cursor only: other entries whose `type` makes cursor-agent drop the
    /// whole file (`"streamable-http"`), so Keenable doesn't load either.
    /// configure-mcp never rewrites another server's entry: the user edits it.
    pub rejected_siblings: Vec<RejectedSibling>,
    pub standard_tools_disabled: bool,
    /// Configured with `--keep-builtin-tools` and the built-in tools are on:
    /// left on by choice, so not an issue.
    pub builtin_tools_kept: bool,
    /// Denies exist in ~/.claude.json but not in ~/.claude/settings.json.
    pub has_legacy_deny_only: bool,
    pub duplicate_entries: Vec<String>,
    pub conflicting_mcps: Vec<String>,
}

/// Another server's Cursor entry whose `type` makes cursor-agent drop the file.
#[derive(Debug, Clone, PartialEq)]
pub struct RejectedSibling {
    pub name: String,
    /// A `streamable-http` spelling on a url entry, whose fix is `"http"`.
    /// Any other value is never echoed.
    pub streamable: bool,
    /// What the entry is, which decides the types Cursor takes for it.
    pub shape: EntryShape,
}

/// A Cursor entry is a command (stdio) or a url (http / sse).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EntryShape {
    Command,
    Url,
    Unknown,
}

pub fn get_product_status(ide: &IDEDef, api_key: Option<&str>) -> ProductStatus {
    product_status_of(ide, &read_config_lenient(&ide.config_path), api_key)
}

/// `get_product_status` of an already parsed `config`.
fn product_status_of(ide: &IDEDef, config: &Value, api_key: Option<&str>) -> ProductStatus {
    let existing = config
        .pointer(&format!("/{}/{}", ide.servers_key, ENTRY_NAME))
        .cloned();

    let has_entry = existing.is_some();

    let desired_key = api_key.map(|k| k.to_string());
    let existing_key = existing.as_ref().and_then(extract_entry_api_key);

    // wrong_api_key: both have keys but they differ
    let wrong_api_key =
        existing_key.is_some() && desired_key.is_some() && existing_key != desired_key;

    // missing_api_key: user has a key but the entry doesn't
    let missing_api_key = has_entry && existing_key.is_none() && desired_key.is_some();

    let entry_key_without_login = existing_key.is_some() && desired_key.is_none();

    let uses_legacy_npx = existing.as_ref().and_then(|e| e["command"].as_str()) == Some("npx");

    let outdated_url = !uses_legacy_npx
        && existing.as_ref().is_some_and(|e| {
            extract_url(e) != extract_url(&build_keenable_entry(ide, existing_key.as_deref()))
        });

    let outdated_transport = if uses_legacy_npx {
        None
    } else {
        existing.as_ref().and_then(|e| {
            let wanted = build_keenable_entry(ide, existing_key.as_deref());
            transport_problem(ide, e.get("type"), wanted.get("type"))
        })
    };

    let (standard_tools_disabled, has_legacy_deny_only) = if ide.has_standard_tools {
        if ide.flag == "opencode" {
            let disabled = OPENCODE_STANDARD_TOOLS.iter().all(|tool| {
                config
                    .pointer(&format!("/permission/{}", tool))
                    .and_then(|v| v.as_str())
                    == Some("deny")
            });
            (disabled, false)
        } else {
            // Only check ~/.claude/settings.json for deny (the file Claude Code reads)
            let settings_deny_list = claude_code_settings_path()
                .map(|p| {
                    let settings = read_config_lenient(&p);
                    settings
                        .pointer("/permissions/deny")
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|v| v.as_str().map(String::from))
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default()
                })
                .unwrap_or_default();
            let all_denied = CLAUDE_CODE_STANDARD_TOOLS
                .iter()
                .all(|tool| settings_deny_list.iter().any(|d| d == *tool));

            // Detect legacy-only deny: present in .claude.json but not settings.json
            let legacy_deny_list = config
                .pointer("/permissions/deny")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(String::from))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let has_legacy_only = !all_denied
                && CLAUDE_CODE_STANDARD_TOOLS.iter().any(|tool| {
                    legacy_deny_list.iter().any(|d| d == *tool)
                        && !settings_deny_list.iter().any(|d| d == *tool)
                });

            // Also check that tools are not in allow lists (either file)
            let allow_list = config
                .pointer("/permissions/allow")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(String::from))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let none_allowed_in_config = !CLAUDE_CODE_STANDARD_TOOLS
                .iter()
                .any(|tool| allow_list.iter().any(|a| a == *tool));

            let none_allowed_in_settings = claude_code_settings_path()
                .map(|p| {
                    let settings = read_config_lenient(&p);
                    let allow = settings
                        .pointer("/permissions/allow")
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|v| v.as_str().map(String::from))
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default();
                    !CLAUDE_CODE_STANDARD_TOOLS
                        .iter()
                        .any(|tool| allow.iter().any(|a| a == *tool))
                })
                .unwrap_or(true);

            (
                all_denied && none_allowed_in_config && none_allowed_in_settings,
                has_legacy_only,
            )
        }
    } else {
        (true, false) // not applicable = no issue
    };

    let servers = config
        .get(ide.servers_key)
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();

    let mut duplicate_entries = Vec::new();
    let mut conflicting_mcps = Vec::new();
    let mut rejected_siblings = Vec::new();

    for (name, entry) in &servers {
        if name == ENTRY_NAME {
            continue;
        }
        // A duplicate is removed by configure: never a hand edit.
        if let Some(url) = extract_url(entry)
            && is_keenable_url(&url)
        {
            duplicate_entries.push(name.clone());
            continue;
        }
        if ide.flag == "cursor"
            && let Some(rejected) = cursor_rejected(name, entry)
        {
            rejected_siblings.push(rejected);
        }
        if is_conflicting_name(name) {
            conflicting_mcps.push(name.clone());
        }
    }

    ProductStatus {
        has_entry,
        wrong_api_key,
        missing_api_key,
        entry_key_without_login,
        uses_legacy_npx,
        outdated_url,
        outdated_transport,
        rejected_siblings,
        standard_tools_disabled,
        builtin_tools_kept: ide.has_standard_tools
            && !standard_tools_disabled
            && config::keeps_builtin_tools(ide.flag),
        has_legacy_deny_only,
        duplicate_entries,
        conflicting_mcps,
    }
}

// ── Configure flow ──────────────────────────────────────────────────

pub async fn configure(selected_flags: Vec<String>, yes: bool, verify: bool, keep_builtin: bool) {
    ui::header(&format!("keenable {}", CONFIGURE_CMD));

    // Pre-flight: validate API key (optional — unauth flow works without one)
    ui::label("Keenable CLI");
    // Key validation would report a bad SSL_CERT_FILE as "can't verify"
    // and carry on; it's a setup error, so stop here instead.
    // Client configs always get the production MCP URL, so they get the key
    // saved for production, checked against production, whatever
    // KEENABLE_API_URL says.
    let stored = config::api_key_for(DEFAULT_API_BASE_URL);
    if stored.is_some() {
        crate::api::exit_on_bad_cert_file();
    }
    let api_key: Option<String> = match stored.clone() {
        Some(key) => match validate_api_key_at(DEFAULT_API_BASE_URL, &key).await {
            KeyCheck::Valid => {
                ui::success("API key is valid");
                Some(key)
            }
            KeyCheck::Invalid => {
                ui::warning(
                    "Stored API key is invalid — configuring for free tier (IP-based rate limits)",
                );
                ui::sub_info(&format!("Run {} to fix it", "keenable login".cyan()));
                None
            }
            // Can't verify ≠ invalid: silently stripping the key from client
            // configs over a network blip would break working setups.
            KeyCheck::Unreachable(err) => {
                ui::warning("Could not verify API key (network error) — using the stored key");
                if let Some(err) = err {
                    ui::sub_info(&err.display());
                    err.print_details();
                }
                Some(key)
            }
        },
        None => {
            ui::info("No API key — configuring for free tier (IP-based rate limits)");
            ui::sub_info(&format!(
                "Run {} for higher limits",
                "keenable login".cyan()
            ));
            None
        }
    };

    let all = all_ides();
    let detected: Vec<&IDEDef> = all.iter().filter(|ide| is_detected(ide)).collect();
    let not_detected: Vec<&IDEDef> = all.iter().filter(|ide| !is_detected(ide)).collect();

    if selected_flags.is_empty() {
        show_configure_status(&detected, &not_detected, api_key.as_deref());
        warn_relocated(&not_detected, &[]);
        if verify {
            eprintln!();
            // Nothing was rewritten: verify with the keys the configured
            // clients hold, even one the pre-flight found rejected (it then
            // fails with the `keenable login` hint instead of passing
            // keylessly). No client configured: the stored production key,
            // the one configure-mcp would give them.
            let keys = keys_held_by_clients(&detected);
            if keys.held.is_empty() && keys.unverifiable.is_empty() {
                exit_unless_verified(&[(stored, Vec::new())], &[]).await;
            } else {
                exit_unless_verified(&keys.held, &keys.unverifiable).await;
            }
        }
    } else {
        let is_all = selected_flags.contains(&"all".to_string());

        // --all: the detected clients. Named by the user: configured even
        // when not detected, since the app may be somewhere we don't look.
        let targets: Vec<&IDEDef> = all
            .iter()
            .filter(|ide| {
                selected_flags.iter().any(|f| f == ide.flag)
                    || (is_all && detected.iter().any(|d| d.flag == ide.flag))
            })
            .collect();
        warn_undetected(&selected_flags, &detected, &targets);
        if is_all {
            warn_relocated(&not_detected, &targets);
        }

        if targets.is_empty() {
            ui::error("No matching clients found to configure");
            ui::hint(NAME_A_CLIENT_HINT);
            eprintln!();
            std::process::exit(1);
        }

        // Everything the run will change, named before anything is written:
        // shown with the prompt, and also under --yes, so the record is in
        // the output (an agent's transcript) either way.
        // The rollback records (managed_deny_tools, managed_allow_removals)
        // go to config.json after each client write: make sure it can take
        // them before anything is changed.
        config::ensure_config_can_be_written();
        let plan = ConfigurePlan::new(&targets, keep_builtin);
        print_plan(&targets, &plan);

        if !confirm_configure(yes, plan.changes_claude_code_permissions) {
            eprintln!();
            return;
        }

        let mut all_ok = true;
        let mut configured: Vec<(&IDEDef, bool)> = Vec::new();
        for ide in &targets {
            ui::label(ide.name);
            let ok = configure_ide(ide, api_key.as_deref(), &plan);
            all_ok &= ok;
            configured.push((ide, ok));
            show_recommendations(ide);
        }
        if !keep_builtin {
            for (ide, ok) in configured {
                print_builtin_tools_off(ide, ok);
            }
        }

        eprintln!();
        if all_ok {
            ui::success("Configuration complete");
        } else {
            ui::error("Some clients could not be configured");
            eprintln!();
            std::process::exit(1);
        }
        if verify {
            exit_unless_verified(&[(api_key, Vec::new())], &[]).await;
        }
    }

    eprintln!();
}

/// What to do when no client is detected.
const NAME_A_CLIENT_HINT: &str = "If a client is installed but wasn't found, name it: for example \
     `keenable configure-mcp --cursor`. `keenable configure-mcp --help` lists the clients";

/// The built-in tools configure turns off for `ide`.
fn standard_tools(ide: &IDEDef) -> &'static [&'static str] {
    if ide.flag == "opencode" {
        OPENCODE_STANDARD_TOOLS
    } else {
        CLAUDE_CODE_STANDARD_TOOLS
    }
}

/// The standard tools of `ide` that its config denies now.
fn standard_tools_off(ide: &IDEDef) -> Vec<&'static str> {
    if ide.flag == "opencode" {
        let config = read_config_lenient(&ide.config_path);
        let denied =
            |tool: &str| config.pointer(&format!("/permission/{tool}")) == Some(&json!("deny"));
        return standard_tools(ide)
            .iter()
            .copied()
            .filter(|t| denied(t))
            .collect();
    }
    let settings = claude_code_settings_path()
        .map(|p| read_config_lenient(&p))
        .unwrap_or_default();
    let denied = permission_list(&settings, "deny");
    standard_tools(ide)
        .iter()
        .copied()
        .filter(|t| denied.iter().any(|d| d == t))
        .collect()
}

/// Said after configuring, so nobody finds the tools missing later. Read
/// from the config, not from `ok`: the tools can be off although adding
/// Keenable failed (Claude Code keeps them in two files).
fn print_builtin_tools_off(ide: &IDEDef, ok: bool) {
    // A client that reads another config: these denies are not its state.
    if !ide.has_standard_tools || relocated_by(ide.flag).is_some() {
        return;
    }
    let off = standard_tools_off(ide);
    if off.is_empty() {
        return;
    }
    let state = format!(
        "{}'s built-in {} {} off",
        ide.name,
        off.join(" and "),
        if off.len() == 1 { "is" } else { "are" },
    );
    let reset = format!("keenable {RESET_CMD} --{}", ide.flag);
    eprintln!();
    // The commands are never wrapped: a flag on the next line is lost when
    // copied. `--keep-builtin-tools` alone turns nothing on: reset comes first.
    if ok {
        ui::info(&format!(
            "{state}, so it searches with Keenable. To have both, undo what configure-mcp turned off (denies you added yourself stay), then add Keenable again:"
        ));
        ui::command_hint(&reset);
        ui::command_hint(&configure_command(ide.flag, true));
    } else {
        ui::warning(&format!(
            "{state}, although its setup did not finish. To turn on what configure-mcp turned off:"
        ));
        ui::command_hint(&reset);
    }
}

// ── --verify ────────────────────────────────────────────────────────

/// The query `--verify` searches for.
const VERIFY_QUERY: &str = "keenable";

/// Timeout of the verify search: longer than a key check, since a search
/// does real work, but short enough not to hang a setup script.
const VERIFY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// The body of the verify search: one result is enough to show it works.
fn verify_body() -> Value {
    json!({"query": VERIFY_QUERY, "max_results": 1})
}

/// The verify search's endpoint on production: the keyed search with a key,
/// the keyless one without (what the configured clients will use).
fn verify_url(authenticated: bool) -> String {
    let path = if authenticated {
        "/v1/search"
    } else {
        "/v1/search/public"
    };
    crate::api::api_url_at(DEFAULT_API_BASE_URL, path)
}

/// One search against production, direct (never through the daemon or a
/// `KEENABLE_API_URL` override: client configs always point at production),
/// with `api_key` (the production key configure-mcp writes into client
/// configs) or keyless without one.
async fn verify_search(api_key: Option<&str>) -> Result<(), Box<crate::api::ApiError>> {
    use crate::api::{ApiError, api_key_client, bare_client, handle_response};
    let client = match api_key {
        Some(key) => api_key_client(key),
        None => bare_client(),
    }
    .map_err(|e| Box::new(ApiError::from(e)))?;
    let resp = client
        .post(verify_url(api_key.is_some()))
        .json(&verify_body())
        .timeout(VERIFY_TIMEOUT)
        .send()
        .await
        .map_err(|e| Box::new(ApiError::from_transport(&e)))?;
    let data = handle_response(resp).await?;
    if data["results"].is_array() {
        Ok(())
    } else {
        Err(Box::new(ApiError {
            error: "Unexpected search answer".into(),
            message: Some("it has no results list".into()),
            ..Default::default()
        }))
    }
}

/// What standalone `--verify` checks: each distinct key (None: keyless)
/// the configured clients send, with the names of the clients that send
/// it, and the clients it can't check, with why.
#[derive(Default)]
struct ClientKeys {
    held: Vec<(Option<String>, Vec<&'static str>)>,
    unverifiable: Vec<String>,
}

/// The keys the configured clients among `detected` send. A key is only
/// collected from an entry that points at the production MCP endpoint, so
/// a key for another server is never sent to production; such an entry,
/// or a config that can't be read, is unverifiable.
fn keys_held_by_clients(detected: &[&IDEDef]) -> ClientKeys {
    let production = [Some(mcp_url()), Some(mcp_public_url())];
    let mut keys = ClientKeys::default();
    for ide in detected {
        let config = match read_config(&ide.config_path) {
            Ok(config) => config,
            Err(e) => {
                keys.unverifiable.push(format!(
                    "{}: can't read {}: {e}",
                    ide.name,
                    ide.config_path.display()
                ));
                continue;
            }
        };
        let Some(entry) = config.pointer(&format!("/{}/{}", ide.servers_key, ENTRY_NAME)) else {
            continue;
        };
        if !production.contains(&extract_url(entry)) {
            keys.unverifiable.push(format!(
                "{}: its entry doesn't point at {}, so its key isn't sent there",
                ide.name,
                mcp_url()
            ));
            continue;
        }
        let key = extract_entry_api_key(entry);
        match keys.held.iter_mut().find(|(k, _)| *k == key) {
            Some((_, names)) => names.push(ide.name),
            None => keys.held.push((key, vec![ide.name])),
        }
    }
    keys
}

/// `configure-mcp --verify`: one verify search per key (after configuring,
/// the key the clients were just given; in status mode, each key the
/// clients hold, labeled with their names; keys are never shown). Prints
/// `Verify: search ok (87 ms)` or the failure with its fix; exits 1 when
/// any search failed or a client couldn't be checked (`unverifiable`).
async fn exit_unless_verified(
    keys: &[(Option<String>, Vec<&'static str>)],
    unverifiable: &[String],
) {
    let mut failed = !unverifiable.is_empty();
    for why in unverifiable {
        ui::error(&format!("Verify: not checked: {}", ui::one_line(why)));
    }
    for (api_key, clients) in keys {
        let label = if clients.is_empty() {
            "Verify".to_string()
        } else {
            format!("Verify ({})", clients.join(", "))
        };
        let started = std::time::Instant::now();
        match verify_search(api_key.as_deref()).await {
            Ok(()) => ui::success(&format!(
                "{label}: search ok ({} ms)",
                started.elapsed().as_millis()
            )),
            Err(err) => {
                // Server text may echo the key: mask it before showing any.
                let err = match api_key {
                    Some(key) => crate::commands::status::redact(*err, key),
                    None => *err,
                };
                ui::error(&format!("{label}: search failed: {}", err.display()));
                crate::commands::search::print_error_hints(&err, api_key.is_some());
                failed = true;
            }
        }
    }
    if failed {
        eprintln!();
        std::process::exit(1);
    }
}

fn configure_ide(ide: &IDEDef, api_key: Option<&str>, plan: &ConfigurePlan) -> bool {
    let Some(mut config) = read_config_for_write(&ide.config_path, "Fix the file and re-run.")
    else {
        return false;
    };
    let before = config.clone();
    let log = LogCtx::new(CONFIGURE_CMD, ide);
    let mut config_changed = false;
    let mut ok = true;
    let mut main_allow_removed: Vec<String> = Vec::new();
    let mut opencode_deny_added = false;

    // Step 1: Remove duplicate entries (other names pointing at Keenable's URL)
    let servers = config
        .get(ide.servers_key)
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();

    let mut duplicate_entries: Vec<String> = Vec::new();
    let mut conflicts: Vec<String> = Vec::new();

    for (name, entry) in &servers {
        if name == ENTRY_NAME {
            continue;
        }
        if let Some(url) = extract_url(entry)
            && is_keenable_url(&url)
        {
            duplicate_entries.push(name.clone());
            continue;
        }
        if is_conflicting_name(name) {
            conflicts.push(name.clone());
        }
    }

    if !duplicate_entries.is_empty() {
        for name in &duplicate_entries {
            if let Some(obj) = config
                .get_mut(ide.servers_key)
                .and_then(|v| v.as_object_mut())
            {
                obj.remove(name.as_str());
            }
        }
        config_changed = true;
        ui::sub_success(&format!(
            "Removed duplicate entries: {}",
            ui::one_line(&duplicate_entries.join(", "))
        ));
    }

    if !conflicts.is_empty() {
        ui::sub_warning(&format!(
            "Other search MCPs found: {}",
            ui::one_line(&conflicts.join(", "))
        ));
    }

    // Not ours to rewrite, but it keeps cursor-agent from loading Keenable.
    // (Duplicates are gone by now.)
    if ide.flag == "cursor" {
        let rejected: Vec<RejectedSibling> = config
            .get(ide.servers_key)
            .and_then(|v| v.as_object())
            .into_iter()
            .flatten()
            .filter(|(name, _)| name.as_str() != ENTRY_NAME)
            .filter_map(|(name, entry)| cursor_rejected(name, entry))
            .collect();
        if let Some(issue) = rejected_siblings_issue(ide, &rejected) {
            ui::sub_warning(&ui::one_line(&issue));
        }
    }

    // Step 2: Add/update the Keenable MCP entry
    let desired = build_keenable_entry(ide, api_key);
    let existing = config
        .pointer(&format!("/{}/{}", ide.servers_key, ENTRY_NAME))
        .cloned();

    match existing {
        Some(ref entry) if *entry == desired => {
            ui::sub_done(&format!("{} already configured", DISPLAY_NAME));
        }
        Some(ref entry) => {
            let existing_key = extract_entry_api_key(entry);
            let desired_key = api_key.map(|k| k.to_string());
            if existing_key != desired_key {
                if existing_key.is_some() && desired_key.is_some() {
                    ui::sub_warning(&format!("Updating API key in {} entry", DISPLAY_NAME));
                } else if existing_key.is_none() && desired_key.is_some() {
                    ui::sub_warning(&format!("Adding API key to {} entry", DISPLAY_NAME));
                } else if existing_key.is_some() && desired_key.is_none() {
                    ui::sub_warning(&format!(
                        "Removing API key from {} entry (switching to free tier)",
                        DISPLAY_NAME
                    ));
                }
            }
            if entry["command"].as_str() == Some("npx") {
                ui::sub_warning(
                    "Replacing npx mcp-remote with a direct HTTP entry (no Node.js needed)",
                );
            }
            config[ide.servers_key][ENTRY_NAME] = desired;
            config_changed = true;
            ui::sub_success(&format!("{} updated", DISPLAY_NAME));
        }
        None => {
            ensure_object(&mut config, ide.servers_key);
            config[ide.servers_key][ENTRY_NAME] = desired;
            config_changed = true;
            ui::sub_success(&format!("{} added", DISPLAY_NAME));
        }
    }

    // Step 3: Disable standard tools where the client has them, unless the
    // user chose to keep them.
    if ide.has_standard_tools {
        // A fresh setup that leaves the denies as they are: record that
        // configure owns none, so reset leaves the user's own. An existing
        // entry (under any name) without a record is an older setup whose
        // denies configure made: leave it unrecorded, so reset removes them
        // as before. Denies this run adds are recorded once written; until
        // then reset must be able to remove them too.
        let leaves_denies = plan.keep_builtin
            || relocated_by(ide.flag).is_some()
            || standard_tools_off(ide).len() == standard_tools(ide).len();
        if existing.is_none() && duplicate_entries.is_empty() && leaves_denies {
            if ide.flag == "claude-code" && config::get_managed_deny_tools().is_none() {
                config::add_managed_deny_tools(&[]);
            }
            if ide.flag == "opencode" && config::get_opencode_deny_managed().is_none() {
                config::set_opencode_deny_managed(false);
            }
        }
        if plan.keep_builtin {
            ui::sub_done(&format!(
                "Built-in search tools left as they are ({})",
                "--keep-builtin-tools"
            ));
        } else if let Some(var) = relocated_by(ide.flag) {
            ui::sub_done(&format!(
                "Built-in search tools left as they are ({var} is set)"
            ));
        } else if ide.flag == "opencode" {
            opencode_deny_added = disable_opencode_standard_tools(&mut config, &mut config_changed);
        } else if !plan.changes_claude_code_permissions {
            // The plan (and the confirmation) found nothing to change: make
            // no permission change now either, even if a file changed since.
            ui::sub_done(&format!(
                "Standard tools already disabled: {}",
                CLAUDE_CODE_STANDARD_TOOLS.join(", ")
            ));
        } else {
            for path in &plan.projects.unreadable {
                // It may allow a standard tool: the setup isn't complete.
                ok = false;
                ui::sub_error(&format!(
                    "{} can't be read or parsed: fix it, then run configure-mcp again",
                    ui::one_line(&display_path(path))
                ));
            }
            let outcome = disable_standard_tools(
                &mut config,
                &mut config_changed,
                &plan.projects.planned,
                &log,
            );
            ok &= outcome.ok;
            main_allow_removed = outcome.main_allow_removed;
        }
    }

    if config_changed {
        if let Err(e) = write_logged(&ide.config_path, &before, &config, &log) {
            ui::sub_error(&format!(
                "Failed to write {}: {}",
                ide.config_path.display(),
                e
            ));
            return false;
        }
        config::add_managed_allow_removal(&ide.config_path, &main_allow_removed);
        if opencode_deny_added {
            config::set_opencode_deny_managed(true);
        }
    }
    if ide.has_standard_tools {
        config::set_keeps_builtin_tools(ide.flag, plan.keep_builtin);
    }
    ok
}

// ── Plan, change log ────────────────────────────────────────────────

/// A settings file and the standard tools in its allow list.
struct ToolsInFile {
    path: PathBuf,
    tools: Vec<String>,
}

/// The project settings files `scan_project_allow_lists` found.
#[derive(Default)]
struct ProjectScan {
    /// Files whose allow list holds a standard tool.
    planned: Vec<ToolsInFile>,
    /// Files that can't be read or parsed: left untouched.
    unreadable: Vec<PathBuf>,
}

/// What a configure run will change, worked out before the prompt.
struct ConfigurePlan {
    /// `--keep-builtin-tools`: add Keenable, leave the built-in tools on.
    keep_builtin: bool,
    /// Project `.claude/settings.local.json` files (Claude Code only).
    projects: ProjectScan,
    /// The run would change Claude Code's tool permissions (a deny to add,
    /// an allow entry to remove), or that can't be told from its files.
    changes_claude_code_permissions: bool,
}

impl ConfigurePlan {
    fn new(targets: &[&IDEDef], keep_builtin: bool) -> Self {
        // Claude Code's permissions change only without --keep-builtin-tools.
        let claude = targets
            .iter()
            .find(|i| i.flag == "claude-code")
            // With CLAUDE_CONFIG_DIR set, Claude Code may read our denies but
            // not our entry: it would have no search at all.
            .filter(|ide| !keep_builtin && relocated_by(ide.flag).is_none());
        let (projects, changes_claude_code_permissions) = match claude {
            Some(ide) => {
                let projects = scan_project_allow_lists();
                let changes = !projects.planned.is_empty()
                    || !projects.unreadable.is_empty()
                    || claude_permissions_need_change(&ide.config_path);
                (projects, changes)
            }
            None => (ProjectScan::default(), false),
        };
        Self {
            keep_builtin,
            projects,
            changes_claude_code_permissions,
        }
    }
}

/// Whether configuring Claude Code would change its permissions in
/// `~/.claude.json` (`main`) or `~/.claude/settings.json`: a standard tool
/// allowed in either, a legacy deny in `main`, or a deny missing from
/// settings.json. A file that can't be read counts as a change.
fn claude_permissions_need_change(main: &Path) -> bool {
    let Ok(main_config) = read_config(&main.to_path_buf()) else {
        return true;
    };
    if !allowed_standard_tools(&main_config).is_empty()
        || !standard_tools_in(&permission_list(&main_config, "deny")).is_empty()
    {
        return true;
    }
    let Some(settings_path) = claude_code_settings_path() else {
        return false;
    };
    let Ok(settings) = read_config(&settings_path) else {
        return true;
    };
    !allowed_standard_tools(&settings).is_empty()
        || standard_tools_in(&permission_list(&settings, "deny")).len()
            < CLAUDE_CODE_STANDARD_TOOLS.len()
}

/// How many project files the plan lists before "and N more".
const PLAN_MAX_FILES: usize = 10;

/// A path under the home directory as `~/…`.
pub(crate) fn display_path(path: &Path) -> String {
    match config::home_dir().and_then(|h| path.strip_prefix(&h).ok().map(Path::to_path_buf)) {
        // Slash-separated on every platform, so the plan reads the same on
        // Windows (and tests can match it).
        Some(rel) => format!(
            "~/{}",
            rel.components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/")
        ),
        None => path.display().to_string(),
    }
}

fn print_plan(targets: &[&IDEDef], plan: &ConfigurePlan) {
    eprintln!();
    ui::label("Planned changes");
    for ide in targets {
        ui::label(ide.name);
        if let Some(issue) = relocated_issue(ide) {
            ui::sub_warning(&issue);
        }
        ui::sub_info(&format!(
            "{}: add or update the {} MCP entry, remove duplicate Keenable entries",
            display_path(&ide.config_path),
            ENTRY_NAME
        ));
        if !ide.has_standard_tools {
            continue;
        }
        if plan.keep_builtin {
            ui::sub_info("Built-in search tools stay on (--keep-builtin-tools)");
        } else if relocated_by(ide.flag).is_some() {
            ui::sub_info("Built-in search tools are left as they are");
        } else if ide.flag == "opencode" {
            ui::sub_info(&format!(
                "{}: turn off the built-in search tool (set {} to \"deny\"); --keep-builtin-tools leaves it on",
                display_path(&ide.config_path),
                OPENCODE_STANDARD_TOOLS
                    .iter()
                    .map(|t| format!("permission.{t}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        } else {
            let tools = CLAUDE_CODE_STANDARD_TOOLS.join(", ");
            ui::sub_info(&format!(
                "{}: remove {tools} from its allow list",
                display_path(&ide.config_path)
            ));
            if let Some(settings) = claude_code_settings_path() {
                ui::sub_info(&format!(
                    "{}: turn off the built-in {tools} (add them to permissions.deny, remove them from its allow list); --keep-builtin-tools leaves them on",
                    display_path(&settings)
                ));
            }
            let planned = &plan.projects.planned;
            if planned.is_empty() {
                ui::sub_info("No project .claude/settings.local.json allows them: none changes");
            } else {
                ui::sub_info(&format!(
                    "Remove them from the allow list of {} project file(s) (reset puts them back):",
                    planned.len()
                ));
                for file in planned.iter().take(PLAN_MAX_FILES) {
                    ui::sub_info(&format!(
                        "{} ({})",
                        ui::one_line(&display_path(&file.path)),
                        file.tools.join(", ")
                    ));
                }
                if planned.len() > PLAN_MAX_FILES {
                    ui::sub_info(&format!("and {} more", planned.len() - PLAN_MAX_FILES));
                }
            }
            for path in &plan.projects.unreadable {
                ui::sub_warning(&format!(
                    "{} can't be read or parsed: left untouched, and configure-mcp will exit 1",
                    ui::one_line(&display_path(path))
                ));
            }
        }
    }
    ui::hint(&format!(
        "Every change is logged in {}. `keenable reset` removes Keenable and undoes the permission changes; MCP entries replaced or removed as duplicates are not backed up",
        change_log::display_path()
    ));
}

/// Who is changing which client, for the change log.
struct LogCtx {
    command: &'static str,
    client: &'static str,
    servers_key: &'static str,
}

impl LogCtx {
    fn new(command: &'static str, ide: &IDEDef) -> Self {
        Self {
            command,
            client: ide.name,
            servers_key: ide.servers_key,
        }
    }
}

/// Write `after` to `path`, then log what changed from `before`.
fn write_logged(
    path: &PathBuf,
    before: &Value,
    after: &Value,
    log: &LogCtx,
) -> std::io::Result<()> {
    write_config(path, after)?;
    change_log::record(
        log.command,
        log.client,
        path,
        change_log::diff(before, after, log.servers_key),
    );
    Ok(())
}

// ── Reset flow ──────────────────────────────────────────────────────

pub fn reset(selected_flags: Vec<String>, yes: bool) {
    ui::header(&format!("keenable {}", RESET_CMD));

    let all = all_ides();
    let detected: Vec<&IDEDef> = all.iter().filter(|ide| is_detected(ide)).collect();

    let configured: Vec<&IDEDef> = detected
        .iter()
        .filter(|ide| {
            has_product_entry(ide)
                || (ide.flag == "codex" && has_codex_apps_cache())
                // Permission changes still to undo, even when the entry is
                // gone (removed by hand, or a reset that failed halfway).
                || (ide.flag == "claude-code" && has_pending_claude_records())
        })
        .copied()
        .collect();

    if selected_flags.is_empty() {
        show_reset_status(&configured);
    } else {
        let is_all = selected_flags.contains(&"all".to_string());

        let targets: Vec<&IDEDef> = if is_all {
            configured.clone()
        } else {
            configured
                .iter()
                .filter(|ide| selected_flags.contains(&ide.flag.to_string()))
                .copied()
                .collect()
        };

        if is_all && selected_flags.len() > 1 {
            ui::warning(
                "--all selects every configured client; individual client flags are ignored",
            );
        }
        if !is_all {
            for flag in &selected_flags {
                let matched = all.iter().any(|ide| ide.flag == flag.as_str());
                let configured_match = configured.iter().any(|ide| ide.flag == flag.as_str());
                if !matched {
                    ui::warning(&format!("Unknown client: --{}", flag));
                } else if !configured_match {
                    let ide_name = all
                        .iter()
                        .find(|ide| ide.flag == flag.as_str())
                        .unwrap()
                        .name;
                    let is_installed = detected.iter().any(|ide| ide.flag == flag.as_str());
                    if !is_installed {
                        ui::warning(&format!("{} is not installed", ide_name));
                    } else {
                        ui::warning(&format!(
                            "{} doesn't have {} configured",
                            ide_name, DISPLAY_NAME
                        ));
                    }
                }
            }
        }

        if targets.is_empty() {
            ui::info(&format!(
                "No clients with {} configuration found to reset.",
                DISPLAY_NAME
            ));
            eprintln!();
            return;
        }

        let target_names: Vec<&str> = targets.iter().map(|ide| ide.name).collect();

        ui::save_cursor();
        let claude = targets.iter().find(|ide| ide.flag == "claude-code");
        let restores = claude.map(|ide| claude_reset_plan(&ide.config_path));
        if let Some(plan) = &restores {
            print_reset_plan(plan);
        }
        let changes_claude_permissions = restores.as_ref().is_some_and(|p| !p.is_empty());
        if !confirm_reset(&target_names, changes_claude_permissions, yes) {
            eprintln!();
            return;
        }
        ui::restore_and_clear();

        ui::label("Your Clients");
        for ide in &targets {
            eprintln!("   {} {}", "✓".green(), ide.name.green());
        }

        let mut all_ok = true;
        for ide in &targets {
            ui::label(ide.name);
            all_ok &= reset_ide(ide, restores.as_ref());
        }

        eprintln!();
        if all_ok {
            ui::success("Reset complete");
        } else {
            ui::error("Some clients could not be reset");
            eprintln!();
            std::process::exit(1);
        }
    }

    eprintln!();
}

/// Reset one client. `claude_plan` is the Claude Code permission plan shown
/// (and approved) before the prompt: reset makes no permission change
/// outside it, even if a file changed since.
fn reset_ide(ide: &IDEDef, claude_plan: Option<&ClaudeResetPlan>) -> bool {
    let Some(mut config) = read_config_for_write(&ide.config_path, "Fix the file and re-run.")
    else {
        return false;
    };
    let before = config.clone();
    let log = LogCtx::new(RESET_CMD, ide);
    let mut config_changed = false;
    let mut ok = true;

    // Step 1: Remove the Keenable MCP entry
    if let Some(servers) = config
        .get_mut(ide.servers_key)
        .and_then(|v| v.as_object_mut())
    {
        if servers.remove(ENTRY_NAME).is_some() {
            config_changed = true;
            ui::sub_success(&format!("Removed {} entry", DISPLAY_NAME));
        } else {
            ui::sub_done(&format!("No {} entry to remove", DISPLAY_NAME));
        }
    } else {
        ui::sub_done(&format!("No {} entry to remove", DISPLAY_NAME));
    }

    // Step 2: Remove any other entries pointing at Keenable's URL
    let servers = config
        .get(ide.servers_key)
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();

    let mut other_entries: Vec<String> = Vec::new();
    for (name, entry) in &servers {
        if let Some(url) = extract_url(entry)
            && is_keenable_url(&url)
        {
            other_entries.push(name.clone());
        }
    }

    if !other_entries.is_empty() {
        for name in &other_entries {
            if let Some(obj) = config
                .get_mut(ide.servers_key)
                .and_then(|v| v.as_object_mut())
            {
                obj.remove(name.as_str());
            }
        }
        config_changed = true;
        ui::sub_success(&format!(
            "Removed additional {} entries: {}",
            DISPLAY_NAME,
            other_entries.join(", ")
        ));
    }

    // Step 3: Restore standard tools where the client has them
    let mut main_allow_restored = false;
    if ide.has_standard_tools {
        if ide.flag == "opencode" && config::get_opencode_deny_managed() == Some(false) {
            // configure never wrote the deny: it is the user's.
            ui::sub_done(
                "Built-in search tools were not disabled by configure — leaving them as-is",
            );
        } else if ide.flag == "opencode" {
            restore_opencode_standard_tools(&mut config, &mut config_changed);
        } else {
            let empty = ClaudeResetPlan::default();
            let plan = claude_plan.unwrap_or(&empty);
            ok &= restore_standard_tools(&mut config, &mut config_changed, plan, &log);
            // Allow entries configure-mcp took out of other settings files.
            let (restored, main_had_record) = restore_allow_lists(
                &ide.config_path,
                &mut config,
                &mut config_changed,
                plan,
                &log,
            );
            ok &= restored;
            main_allow_restored = main_had_record;
        }
    }

    // Step 4: Clean Codex Apps cache if applicable
    if ide.flag == "codex" {
        clean_codex_apps_cache();
    }

    if config_changed && let Err(e) = write_logged(&ide.config_path, &before, &config, &log) {
        ui::sub_error(&format!(
            "Failed to write {}: {}",
            ide.config_path.display(),
            e
        ));
        return false;
    }
    if main_allow_restored {
        config::remove_managed_allow_removal(&ide.config_path);
    }
    if ide.flag == "opencode" {
        config::clear_opencode_deny_managed();
    }
    // The denies are undone; forget the record once nothing is left to
    // restore (until then `[]` keeps a retry from removing the user's).
    if ide.flag == "claude-code" && config::get_managed_allow_removals().is_empty() {
        config::clear_managed_deny_tools();
    }
    if ide.has_standard_tools {
        config::set_keeps_builtin_tools(ide.flag, false);
    }
    ok
}

// ── Status display ──────────────────────────────────────────────────

fn show_configure_status(detected: &[&IDEDef], not_detected: &[&IDEDef], api_key: Option<&str>) {
    ui::label("Your Clients");

    if detected.is_empty() {
        ui::info("No supported clients detected.");
        ui::hint(NAME_A_CLIENT_HINT);
        return;
    }

    // Clients configure-mcp would fix, and whether any detected client keeps
    // its built-in tools (then never offer --all, which would turn them off).
    let mut needs: Vec<(&str, bool)> = Vec::new();
    let mut any_keeps = false;

    for ide in detected {
        let keeps = config::keeps_builtin_tools(ide.flag);
        any_keeps |= keeps;
        let status = get_product_status(ide, api_key);

        // One list for status mode and doctor: an issue doctor reports is
        // never a green check here.
        let issues = status_issues(ide, &status);
        let has_issues = !issues.is_empty();

        if !status.has_entry && relocated_by(ide.flag).is_some() {
            eprintln!("   {} {}", "⚠".yellow(), ide.name.yellow());
            show_status_issues(&Vec::from_iter(relocated_issue(ide)));
        } else if !status.has_entry {
            needs.push((ide.flag, keeps));
            eprintln!("   {} {}", "✗".red(), ide.name);
            eprintln!(
                "      {}",
                format!("- Run {}", configure_command(ide.flag, keeps)).dimmed()
            );
            if let Some(issue) = rejected_siblings_issue(ide, &status.rejected_siblings) {
                show_status_issues(&[issue]);
            }
        } else if has_issues {
            // A hand edit or another search MCP alone: configure changes nothing.
            if needs_configure(ide, &status) {
                needs.push((ide.flag, keeps));
            }
            eprintln!("   {} {}", "⚠".yellow(), ide.name.yellow());
            show_status_issues(&issues);
            show_recommendations(ide);
        } else {
            eprintln!("   {} {}", "✓".green(), ide.name.green());
            show_recommendations(ide);
        }
        if status.has_entry && status.builtin_tools_kept {
            ui::sub_info("Built-in search tools kept on (--keep-builtin-tools)");
        }
    }

    if !not_detected.is_empty() {
        let names: Vec<&str> = not_detected.iter().map(|ide| ide.name).collect();
        eprintln!();
        ui::info(&format!(
            "{} {}",
            "Not found:".dimmed(),
            names.join(", ").dimmed()
        ));
    }

    match configure_commands(&needs, any_keeps).as_slice() {
        [] => {}
        [all] if all.ends_with(" --all") => ui::hint(&format!(
            "Run {} to configure all detected clients at once",
            all.cyan()
        )),
        commands => {
            // One per line, never wrapped: a flag split from its command
            // would be lost when copied.
            ui::hint("Run:");
            for command in commands {
                eprintln!("      {}", ui::one_line(command).cyan());
            }
        }
    }
}

fn show_status_issues(issues: &[String]) {
    // Issues quote entry names from the client's config: strip controls.
    for issue in issues {
        ui::sub_warning(&ui::one_line(issue));
    }
}

/// Whether running configure-mcp for this client would change something:
/// no Keenable entry yet (in the config the client reads), or any issue of
/// kind `Configure`.
fn needs_configure(ide: &IDEDef, status: &ProductStatus) -> bool {
    (!status.has_entry && relocated_by(ide.flag).is_none())
        || classified_issues(ide, status)
            .iter()
            .any(|i| i.kind == IssueKind::Configure)
}

/// Said wherever a client reads a config we neither check nor write.
fn relocated_issue(ide: &IDEDef) -> Option<String> {
    let var = relocated_by(ide.flag)?;
    Some(format!(
        "{var} is set, so {} reads another config, which configure-mcp doesn't check or write: add Keenable there by hand, if it isn't there yet",
        ide.name
    ))
}

/// Built-in tools still on, and not because the user chose
/// `--keep-builtin-tools` or because configure leaves them (moved config).
fn standard_tools_issue(ide: &IDEDef, status: &ProductStatus) -> bool {
    ide.has_standard_tools
        && !status.standard_tools_disabled
        && !status.builtin_tools_kept
        && relocated_by(ide.flag).is_none()
}

/// Transport names that are printed back as they are; any other `type` is
/// reported without its value (a malformed config may hold a key there, or
/// terminal controls).
const KNOWN_TRANSPORTS: &[&str] = &[
    "http",
    "streamable-http",
    "streamableHttp",
    "streamable_http",
    "sse",
    "stdio",
    "remote",
    "local",
];

/// Why an entry's `type` won't load, as a label safe to print, or `None`
/// when the client accepts it: the type configure writes, or an alias the
/// client documents: for Cursor, no type or `"http"` (cursor-agent loads
/// both and skips `"streamable-http"`); for Claude Code, `"streamable-http"`
/// for `"http"` (https://code.claude.com/docs/en/mcp).
fn transport_problem(
    ide: &IDEDef,
    found: Option<&Value>,
    wanted: Option<&Value>,
) -> Option<String> {
    let alias = match ide.flag {
        "cursor" => found.is_none() || found == Some(&json!("http")),
        "claude-code" => wanted == Some(&json!("http")) && found == Some(&json!("streamable-http")),
        _ => false,
    };
    if found == wanted || alias {
        return None;
    }
    Some(match found {
        None => "missing".to_string(),
        Some(Value::String(t)) if KNOWN_TRANSPORTS.contains(&t.as_str()) => format!("\"{t}\""),
        Some(_) => "invalid".to_string(),
    })
}

/// An entry whose explicit `type` makes cursor-agent drop the whole config
/// file: its parser takes `"stdio"` for a command and `"http"` or `"sse"` for
/// a url, and on anything else it falls back to an empty config
/// (https://forum.cursor.com/t/158521/5). No `type` is fine.
fn cursor_rejected(name: &str, entry: &Value) -> Option<RejectedSibling> {
    let found = entry.get("type")?;
    // By usable values, not key presence: `"command": null` beside a url is
    // a url entry.
    let text = |key: &str| {
        entry
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(|v| !v.trim().is_empty())
    };
    let shape = if text("command") {
        EntryShape::Command
    } else if text("url") {
        EntryShape::Url
    } else {
        EntryShape::Unknown
    };
    let t = found.as_str();
    let accepted = match shape {
        EntryShape::Command => t == Some("stdio"),
        EntryShape::Url => matches!(t, Some("http" | "sse")),
        EntryShape::Unknown => matches!(t, Some("stdio" | "http" | "sse")),
    };
    if accepted {
        return None;
    }
    let streamable = shape == EntryShape::Url
        && t.is_some_and(|t| t.to_ascii_lowercase().replace(['-', '_'], "") == "streamablehttp");
    Some(RejectedSibling {
        name: name.to_string(),
        streamable,
        shape,
    })
}

/// What a user does about `rejected` in `path`, as one sentence.
pub fn rejected_siblings_fix(rejected: &[RejectedSibling], path: &std::path::Path) -> String {
    let names = |pick: &dyn Fn(&RejectedSibling) -> bool| -> Vec<&str> {
        rejected
            .iter()
            .filter(|r| pick(r))
            .map(|r| r.name.as_str())
            .collect()
    };
    let mut parts = Vec::new();
    let mut push = |names: Vec<&str>, to: &str| {
        if !names.is_empty() {
            parts.push(format!("set \"type\" on {} to {to}", names.join(", ")));
        }
    };
    push(names(&|r| r.streamable), "\"http\"");
    push(
        names(&|r| !r.streamable && r.shape == EntryShape::Url),
        "\"http\" or \"sse\"",
    );
    push(names(&|r| r.shape == EntryShape::Command), "\"stdio\"");
    push(
        names(&|r| r.shape == EntryShape::Unknown),
        "one Grok Build accepts (\"http\" or \"sse\" for a url, \"stdio\" for a command)",
    );
    format!("In {}, {}", path.display(), parts.join("; "))
}

/// The issue line for `rejected` siblings of `ide`, if any.
fn rejected_siblings_issue(ide: &IDEDef, rejected: &[RejectedSibling]) -> Option<String> {
    if rejected.is_empty() {
        return None;
    }
    let names: Vec<&str> = rejected.iter().map(|r| r.name.as_str()).collect();
    Some(format!(
        "{} loads no server from this file while {} {} a transport type it rejects. {}",
        ide.name,
        names.join(", "),
        if names.len() == 1 { "has" } else { "have" },
        rejected_siblings_fix(rejected, &ide.config_path)
    ))
}

/// The commands that configure the clients in `needs` (flag, recorded
/// `--keep-builtin-tools`): `--all` only when no detected client keeps its
/// built-in tools, since `--all` reconfigures every detected client and
/// would turn them off; else one command per client.
pub fn configure_commands(needs: &[(&str, bool)], any_detected_keeps: bool) -> Vec<String> {
    match needs {
        [] => vec![],
        [(flag, keeps)] => vec![configure_command(flag, *keeps)],
        _ if !any_detected_keeps => vec![format!("keenable {CONFIGURE_CMD} --all")],
        many => many
            .iter()
            .map(|(flag, keeps)| configure_command(flag, *keeps))
            .collect(),
    }
}

/// The `configure-mcp` command that repairs one client, keeping its recorded
/// `--keep-builtin-tools` choice: without the flag, configure would turn the
/// built-in tools off and forget the choice.
pub fn configure_command(flag: &str, keeps_builtin_tools: bool) -> String {
    let keep = if keeps_builtin_tools {
        " --keep-builtin-tools"
    } else {
        ""
    };
    format!("keenable {CONFIGURE_CMD} --{flag}{keep}")
}

/// What a status issue needs: decided where the issue is made, so the
/// warning and the offered repair command come from one list.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum IssueKind {
    /// Running configure-mcp for the client fixes it.
    Configure,
    /// The user edits the file: configure-mcp never rewrites it (another
    /// server's Cursor entry, a config moved by a variable).
    HandEdit,
    /// Only reported (other search MCPs): nothing to run.
    Advisory,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StatusIssue {
    pub kind: IssueKind,
    pub message: String,
}

/// What is wrong with a configured client's Keenable setup, one message per
/// issue: shown by `configure-mcp` (status mode) and `keenable doctor`.
fn status_issues(ide: &IDEDef, status: &ProductStatus) -> Vec<String> {
    classified_issues(ide, status)
        .into_iter()
        .map(|i| i.message)
        .collect()
}

/// `status_issues` with each issue's kind. A new check is added here only.
fn classified_issues(ide: &IDEDef, status: &ProductStatus) -> Vec<StatusIssue> {
    use IssueKind::*;
    let mut issues = Vec::new();
    let mut push = |kind, message: String| issues.push(StatusIssue { kind, message });
    if let Some(issue) = relocated_issue(ide) {
        push(HandEdit, issue);
    }
    if status.uses_legacy_npx {
        push(
            Configure,
            format!(
                "Uses npx mcp-remote (requires Node.js). Re-run {} to switch to a direct HTTP entry",
                CONFIGURE_CMD
            ),
        );
    }
    if status.outdated_url {
        push(
            Configure,
            format!(
                "Points at an older endpoint. Re-run {} to update it",
                CONFIGURE_CMD
            ),
        );
    }
    if let Some(transport) = &status.outdated_transport {
        push(
            Configure,
            format!(
                "Transport type {} is not one {} loads. Run `{}` to update it",
                transport,
                ide.name,
                configure_command(ide.flag, config::keeps_builtin_tools(ide.flag))
            ),
        );
    }
    if let Some(issue) = rejected_siblings_issue(ide, &status.rejected_siblings) {
        push(HandEdit, issue);
    }
    if status.wrong_api_key {
        push(Configure, "Different API key configured".to_string());
    }
    if status.missing_api_key {
        push(
            Configure,
            "Missing API key (configured for free tier)".to_string(),
        );
    }
    if status.entry_key_without_login {
        push(
            Configure,
            format!(
                "Configured with an API key, but none is stored locally — re-running {} would remove it",
                CONFIGURE_CMD
            ),
        );
    }
    if !status.duplicate_entries.is_empty() {
        push(
            Configure,
            format!("Duplicate entries: {}", status.duplicate_entries.join(", ")),
        );
    }
    if !status.conflicting_mcps.is_empty() {
        push(
            Advisory,
            format!(
                "Other search MCPs found: {}",
                status.conflicting_mcps.join(", ")
            ),
        );
    }
    if standard_tools_issue(ide, status) {
        let tools = standard_tools(ide).join(", ");
        push(
            Configure,
            format!("Standard tools ({}) not disabled", tools),
        );
    }
    if status.has_legacy_deny_only {
        push(
            Configure,
            format!(
                "Legacy deny found in .claude.json (ignored by Claude Code). Re-run {} to migrate",
                CONFIGURE_CMD
            ),
        );
    }
    issues
}

fn serialize_recorded_name<S: serde::Serializer>(name: &str, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&super::ide::recorded_name(name))
}

/// One detected client, as `keenable doctor` reports it.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct ClientReport {
    /// Display name, e.g. "Claude Code". In JSON as `recorded_name` gives it.
    #[serde(serialize_with = "serialize_recorded_name")]
    pub name: &'static str,
    /// The `configure-mcp` flag without dashes, e.g. "claude-code".
    pub flag: &'static str,
    /// Whether its config has a `keenable` entry.
    pub configured: bool,
    /// The same issues `configure-mcp` lists in status mode, plus a config
    /// file that can't be read.
    pub issues: Vec<String>,
    /// Configured with `--keep-builtin-tools` and the built-in search
    /// tools are on: a choice, not an issue. In JSON only when true.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub builtin_tools_kept: bool,
    /// The config file, when it can't be read or parsed: `configure-mcp`
    /// refuses to rewrite it, so it has to be fixed first.
    #[serde(skip)]
    pub unreadable: Option<std::path::PathBuf>,
    /// Recorded `--keep-builtin-tools`: the repair command keeps it.
    #[serde(skip)]
    pub keeps_builtin_tools: bool,
    /// What to change by hand, since configure-mcp doesn't: Cursor entries
    /// of other servers that make cursor-agent drop the file, or a config
    /// moved by a variable.
    #[serde(skip)]
    pub hand_fix: Option<String>,
    /// It reads another config than the one checked here.
    #[serde(skip)]
    pub relocated: bool,
    /// Running configure-mcp for it would change something (see
    /// `needs_configure`): not for a hand edit or another search MCP alone.
    #[serde(skip)]
    pub needs_configure: bool,
}

/// Every detected client with its Keenable status, read-only: the same
/// detection and checks as `configure-mcp` without flags. `api_key` is the
/// key client configs should carry (the production key).
pub fn client_reports(api_key: Option<&str>) -> Vec<ClientReport> {
    all_ides()
        .iter()
        .filter(|ide| is_detected(ide))
        .map(|ide| {
            let mut issues = Vec::new();
            let mut unreadable = None;
            // An unreadable file reads as empty, as for configure-mcp's
            // status; say why it looks unconfigured. (`read_config`'s error
            // never quotes the file, which may hold a key.)
            let config = read_config(&ide.config_path).unwrap_or_else(|e| {
                issues.push(ui::one_line(&format!(
                    "Can't read {}: {e}",
                    ide.config_path.display()
                )));
                unreadable = Some(ide.config_path.clone());
                json!({})
            });
            let status = product_status_of(ide, &config, api_key);
            if status.has_entry {
                issues.extend(status_issues(ide, &status));
            } else {
                // Configuring alone won't make it load: say so now.
                issues.extend(relocated_issue(ide));
                issues.extend(rejected_siblings_issue(ide, &status.rejected_siblings));
            }
            ClientReport {
                name: ide.name,
                flag: ide.flag,
                configured: status.has_entry,
                issues,
                builtin_tools_kept: status.has_entry && status.builtin_tools_kept,
                unreadable,
                keeps_builtin_tools: config::keeps_builtin_tools(ide.flag),
                needs_configure: needs_configure(ide, &status),
                hand_fix: relocated_by(ide.flag)
                    .map(|var| {
                        format!(
                            "Add Keenable by hand to the config {} reads with {var} set",
                            ide.name
                        )
                    })
                    .or_else(|| {
                        (!status.rejected_siblings.is_empty()).then(|| {
                            ui::one_line(&rejected_siblings_fix(
                                &status.rejected_siblings,
                                &ide.config_path,
                            ))
                        })
                    }),
                relocated: relocated_by(ide.flag).is_some(),
            }
        })
        .collect()
}

fn show_reset_status(configured: &[&IDEDef]) {
    ui::label("Your Clients");

    if configured.is_empty() {
        ui::info(&format!(
            "No clients have {} configured. Nothing to reset.",
            DISPLAY_NAME
        ));
        return;
    }

    for ide in configured {
        eprintln!("   {} {}", "✓".green(), ide.name.green());
        eprintln!(
            "      {}",
            format!("- Run keenable {} --{}", RESET_CMD, ide.flag).dimmed()
        );
    }

    ui::hint(&format!(
        "Run {} to reset all at once",
        format!("keenable {} --all", RESET_CMD).cyan()
    ));
}

// ── Helpers ─────────────────────────────────────────────────────────

/// Strict read for paths that write the config back. On a read/parse error
/// reports it and returns None — proceeding would replace the user's file
/// with just our entries (see `read_config`).
fn read_config_for_write(path: &std::path::Path, consequence: &str) -> Option<Value> {
    match read_config(&path.to_path_buf()) {
        Ok(c) => Some(c),
        Err(e) => {
            ui::sub_error(&format!(
                "{}: {} — not modifying. {}",
                path.display(),
                e,
                consequence
            ));
            None
        }
    }
}

/// Nested index assignment panics when the key holds a non-object value
/// (hand-edited configs) — reset it to an empty object first.
fn ensure_object(config: &mut Value, key: &str) {
    if !config[key].is_object() {
        config[key] = json!({});
    }
}

/// The entries in `ide`'s config that belong to Keenable: the `keenable`
/// entry and any other entry whose URL points at Keenable (the same match
/// the reset removal step uses).
fn keenable_entries(ide: &IDEDef) -> Vec<Value> {
    let config = read_config_lenient(&ide.config_path);
    let Some(servers) = config.get(ide.servers_key).and_then(|v| v.as_object()) else {
        return Vec::new();
    };
    servers
        .iter()
        .filter(|(name, entry)| {
            name.as_str() == ENTRY_NAME
                || extract_url(entry).is_some_and(|url| is_keenable_url(&url))
        })
        .map(|(_, entry)| entry.clone())
        .collect()
}

/// True when the config holds a Keenable entry.
fn has_product_entry(ide: &IDEDef) -> bool {
    !keenable_entries(ide).is_empty()
}

/// Names of the clients whose MCP config still holds an API key in a
/// Keenable entry (written there by configure-mcp).
pub fn clients_holding_api_key() -> Vec<&'static str> {
    all_ides()
        .iter()
        .filter(|ide| {
            keenable_entries(ide)
                .iter()
                .any(|entry| extract_entry_api_key(entry).is_some())
        })
        .map(|ide| ide.name)
        .collect()
}

fn warn_undetected(selected_flags: &[String], detected: &[&IDEDef], targets: &[&IDEDef]) {
    for flag in selected_flags {
        if flag != "all" && !targets.iter().any(|ide| ide.flag == flag) {
            ui::warning(&format!("Unknown client: --{flag}"));
        }
    }
    for ide in targets {
        if !detected.iter().any(|d| d.flag == ide.flag) {
            ui::warning(&format!(
                "{} was not found on this machine: configuring it anyway, since you named it",
                ide.name
            ));
        }
    }
}

/// Clients left out only because a variable moves their config.
fn warn_relocated(not_detected: &[&IDEDef], targets: &[&IDEDef]) {
    for ide in not_detected {
        if !targets.iter().any(|t| t.flag == ide.flag)
            && installed_but_relocated(ide)
            && let Some(issue) = relocated_issue(ide)
        {
            ui::warning(&issue);
        }
    }
}

// dialoguer reads keys from stdin; with piped stdin it errors and we'd
// silently treat that as "Cancel". Fail loudly with the fix instead. The
// fix sends an agent to the user first: these commands rewrite the
// user's client configs and tool permissions. `env_var_works` is false when
// KEENABLE_YES would not count (an agent changing its own permissions).
fn require_terminal(env_var_works: bool) {
    if !std::io::stdin().is_terminal() {
        ui::error("Confirmation needed, but stdin is not a terminal");
        if env_var_works {
            ui::hint(&format!(
                "Confirm the changes above with the user, then re-run with {} (CI: set {})",
                "--yes".cyan(),
                "KEENABLE_YES=1".cyan()
            ));
        } else {
            ui::hint(&format!(
                "Confirm the changes above with the user, then re-run with {}",
                "--yes".cyan()
            ));
        }
        eprintln!();
        std::process::exit(1);
    }
}

/// The environment variable Claude Code sets in the commands it runs.
const CLAUDE_CODE_ENV: &str = "CLAUDECODE";

/// Running inside Claude Code: `CLAUDECODE` set to a non-empty value other
/// than `0` (Claude Code sets `1`).
pub(crate) fn inside_claude_code() -> bool {
    std::env::var(CLAUDE_CODE_ENV).is_ok_and(|v| !v.trim().is_empty() && v.trim() != "0")
}

/// What to do before a confirmation prompt.
enum Gate {
    /// Go ahead without asking.
    Proceed,
    /// Ask. `self_modifying`: the run changes Claude Code's own tool
    /// permissions from inside Claude Code.
    Ask { self_modifying: bool },
}

/// The shared start of `confirm_configure` and `confirm_reset`. `--yes`
/// always proceeds. When the run changes Claude Code's own tool permissions
/// from inside Claude Code (an agent changing its own tools), only `--yes`
/// or an answered prompt counts: `saved_skip` ("don't ask again") and
/// `KEENABLE_YES` are ignored. Otherwise either skips the prompt. Without a
/// terminal to ask on, it exits 1 with the fix.
fn gate(yes: bool, changes_claude_code_permissions: bool, saved_skip: bool) -> Gate {
    if yes {
        return Gate::Proceed;
    }
    let self_modifying = changes_claude_code_permissions && inside_claude_code();
    if self_modifying {
        ui::warning(
            "Running inside Claude Code, and this changes Claude Code's own tool permissions: \
             only --yes on the command line skips the question (not KEENABLE_YES or \"don't ask again\")",
        );
    } else if env::yes_or(saved_skip) {
        // KEENABLE_YES is read only here, where a prompt would follow, so
        // a status-only run never warns about its value.
        return Gate::Proceed;
    }
    require_terminal(!self_modifying);
    Gate::Ask { self_modifying }
}

/// Whether to go ahead with configuring (see `gate`).
fn confirm_configure(yes: bool, changes_claude_code_permissions: bool) -> bool {
    let self_modifying = match gate(
        yes,
        changes_claude_code_permissions,
        config::get_skip_setup_confirmation(),
    ) {
        Gate::Proceed => return true,
        Gate::Ask { self_modifying } => self_modifying,
    };

    eprintln!();
    eprintln!("   Make the changes above?");
    eprintln!();

    let choices: &[&str] = if self_modifying {
        &["Proceed", "Cancel"]
    } else {
        &["Proceed", "Proceed and don't ask again", "Cancel"]
    };

    let selection = Select::new().items(choices).default(0).interact_opt();

    match selection {
        Ok(Some(0)) => true,
        Ok(Some(1)) if !self_modifying => {
            config::set_skip_setup_confirmation(true);
            ui::hint(&format!(
                "Turn the question back on with {}",
                "keenable config unset skip_setup_confirmation".cyan()
            ));
            true
        }
        _ => {
            eprintln!();
            ui::info("Configuration cancelled.");
            false
        }
    }
}

/// The Claude Code permission changes a reset would make: denies to remove
/// from `~/.claude/settings.json` (and legacy ones from `~/.claude.json`),
/// and allow entries to put back, by file.
#[derive(Default)]
struct ClaudeResetPlan {
    denies: Vec<String>,
    legacy_denies: bool,
    allows: Vec<ToolsInFile>,
}

impl ClaudeResetPlan {
    fn is_empty(&self) -> bool {
        self.denies.is_empty() && !self.legacy_denies && self.allows.is_empty()
    }
}

/// What reset would change in Claude Code's permissions, from the records
/// and the files as they are now (`main` is `~/.claude.json`).
fn claude_reset_plan(main: &Path) -> ClaudeResetPlan {
    let managed = config::get_managed_deny_tools();
    let candidates: Vec<String> = match &managed {
        Some(list) => list.clone(),
        None => CLAUDE_CODE_STANDARD_TOOLS
            .iter()
            .map(|t| t.to_string())
            .collect(),
    };
    // A settings.json that can't be read lists every recorded deny: the
    // reset then fails on it and keeps the record for a retry.
    let denies = match claude_code_settings_path().map(|p| read_config(&p)) {
        Some(Ok(settings)) => {
            let denied_now = permission_list(&settings, "deny");
            candidates
                .into_iter()
                .filter(|t| denied_now.contains(t))
                .collect()
        }
        Some(Err(_)) => candidates,
        None => Vec::new(),
    };
    let legacy_denies = read_config(&main.to_path_buf())
        .map(|c| !standard_tools_in(&permission_list(&c, "deny")).is_empty())
        .unwrap_or(false);
    let allows = config::get_managed_allow_removals()
        .into_iter()
        .map(|(path, tools)| ToolsInFile { path, tools })
        .collect();
    ClaudeResetPlan {
        denies,
        legacy_denies,
        allows,
    }
}

/// Name the permission changes before the reset prompt (and under --yes),
/// so re-allowing a tool is never a surprise.
fn print_reset_plan(plan: &ClaudeResetPlan) {
    if plan.is_empty() {
        return;
    }
    eprintln!();
    ui::label("Claude Code permission changes");
    if !plan.denies.is_empty()
        && let Some(settings) = claude_code_settings_path()
    {
        ui::sub_info(&format!(
            "{}: remove {} from the deny list (configure-mcp added them)",
            display_path(&settings),
            plan.denies.join(", ")
        ));
    }
    if plan.legacy_denies {
        ui::sub_info("~/.claude.json: remove legacy WebSearch/WebFetch denies");
    }
    for file in &plan.allows {
        ui::sub_info(&format!(
            "{}: re-allow {} (configure-mcp removed them)",
            ui::one_line(&display_path(&file.path)),
            file.tools.join(", ")
        ));
    }
}

/// configure-mcp's rollback records for Claude Code that reset still has
/// to apply.
fn has_pending_claude_records() -> bool {
    !config::get_managed_allow_removals().is_empty()
        || config::get_managed_deny_tools().is_some_and(|t| !t.is_empty())
}

/// Whether to go ahead with the reset (see `gate`). Unlike configure, the
/// stored skip_setup_confirmation does not apply: reset is destructive.
/// `changes_claude_permissions`: the reset re-enables Claude Code tools.
fn confirm_reset(ide_names: &[&str], changes_claude_permissions: bool, yes: bool) -> bool {
    if let Gate::Proceed = gate(yes, changes_claude_permissions, false) {
        return true;
    }

    eprintln!();
    let target = if ide_names.len() == 1 {
        ide_names[0].to_string()
    } else {
        format!("{} clients", ide_names.len())
    };

    eprintln!(
        "   This will remove {} from {} and re-enable\n   built-in search tools where applicable.",
        DISPLAY_NAME,
        target.bold()
    );
    eprintln!();

    let choices = &["Proceed", "Cancel"];

    // Destructive op: Enter must not proceed by accident.
    let selection = Select::new().items(choices).default(1).interact_opt();

    match selection {
        Ok(Some(0)) => true,
        _ => {
            eprintln!();
            ui::info("Reset cancelled.");
            false
        }
    }
}

// ── Standard tools ──────────────────────────────────────────────────

/// What `disable_standard_tools` did that the caller finishes.
struct StandardToolsOutcome {
    /// Every write it made succeeded.
    ok: bool,
    /// Tools taken out of the allow list of the client config itself
    /// (`~/.claude.json`); recorded once the caller has written it.
    main_allow_removed: Vec<String>,
}

fn disable_standard_tools(
    config: &mut Value,
    changed: &mut bool,
    project_files: &[ToolsInFile],
    log: &LogCtx,
) -> StandardToolsOutcome {
    let mut ok = true;
    // Claude Code reads permissions from ~/.claude/settings.json — denies in
    // ~/.claude.json are ignored. Migrate legacy entries out instead of
    // adding more.
    let mut legacy_changed = false;
    remove_from_deny_list(config, &mut legacy_changed, CLAUDE_CODE_STANDARD_TOOLS);
    if legacy_changed {
        *changed = true;
        ui::sub_success(
            "Removed legacy deny entries from .claude.json (Claude Code reads settings.json)",
        );
    }

    // Remove from allow list in .claude.json
    let main_allow_removed = remove_from_allow_list(config, changed);

    // Add deny + remove from allow list in ~/.claude/settings.json
    if let Some(settings_path) = claude_code_settings_path() {
        match read_config_for_write(&settings_path, "Standard tools may still be enabled") {
            None => ok = false,
            Some(mut settings) => {
                let before = settings.clone();
                let mut settings_changed = false;
                let deny_result = add_deny_to_settings_quiet(&mut settings, &mut settings_changed);
                let allow_result =
                    remove_from_allow_list_quiet(&mut settings, &mut settings_changed);
                if settings_changed {
                    match write_logged(&settings_path, &before, &settings, log) {
                        Ok(()) => {
                            match deny_result {
                                Some((msg, added)) => {
                                    // Record what we added so reset restores
                                    // only that, not denies the user set.
                                    config::add_managed_deny_tools(&added);
                                    ui::sub_success(&msg);
                                }
                                None => config::add_managed_deny_tools(&[]),
                            }
                            if let Some((msg, removed)) = allow_result {
                                config::add_managed_allow_removal(&settings_path, &removed);
                                ui::sub_success(&msg);
                            }
                        }
                        Err(e) => {
                            ok = false;
                            ui::sub_error(&format!(
                                "Failed to write {}: {}. Standard tools may still be enabled",
                                settings_path.display(),
                                e
                            ));
                        }
                    }
                } else {
                    config::add_managed_deny_tools(&[]);
                    ui::sub_done(&format!(
                        "Standard tools already disabled: {}",
                        CLAUDE_CODE_STANDARD_TOOLS.join(", ")
                    ));
                }
            }
        }
    }

    // Project-level .claude/settings.local.json files the plan listed.
    ok &= remove_from_project_allow_lists(project_files, log);

    StandardToolsOutcome {
        ok,
        main_allow_removed,
    }
}

/// Remove standard tools from a `permissions.allow` list, printing what was
/// removed. Returns the removed tools.
fn remove_from_allow_list(config: &mut Value, changed: &mut bool) -> Vec<String> {
    match remove_from_allow_list_quiet(config, changed) {
        Some((msg, removed)) => {
            ui::sub_success(&msg);
            removed
        }
        None => Vec::new(),
    }
}

/// Add standard tools to the `permissions.deny` list in a settings file.
/// Returns a success message and the tools added, if changes were made
/// (caller prints and records after a successful write).
fn add_deny_to_settings_quiet(
    config: &mut Value,
    changed: &mut bool,
) -> Option<(String, Vec<String>)> {
    let deny_list = config
        .pointer("/permissions/deny")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    let added: Vec<String> = CLAUDE_CODE_STANDARD_TOOLS
        .iter()
        .filter(|tool| !deny_list.iter().any(|d| d == **tool))
        .map(|s| s.to_string())
        .collect();

    if !added.is_empty() {
        let msg = format!("Added {} to settings.json deny list", added.join(", "));
        let mut new_deny = deny_list;
        new_deny.extend(added.iter().cloned());
        ensure_object(config, "permissions");
        config["permissions"]["deny"] = json!(new_deny);
        *changed = true;
        Some((msg, added))
    } else {
        None
    }
}

/// Project-level `.claude/settings.local.json` files whose allow list holds
/// a standard tool, with those tools. Walks common project directories
/// (`~/dev`, `~/projects`, `~/src`, `~/repos`, `~/work`, `~/code`, 3 levels
/// deep) and the home directory itself. Unparseable files are left out
/// (and left untouched).
fn scan_project_allow_lists() -> ProjectScan {
    let Some(home) = crate::config::home_dir() else {
        return ProjectScan::default();
    };

    let search_dirs = ["dev", "projects", "src", "repos", "work", "code"];
    let mut settings_files: Vec<PathBuf> = Vec::new();

    for dir in &search_dirs {
        let search_root = home.join(dir);
        if search_root.is_dir() {
            find_claude_settings(&search_root, &mut settings_files, 0, 3);
        }
    }

    // Also check home directory itself (for projects directly under ~)
    find_claude_settings(&home, &mut settings_files, 0, 1);
    settings_files.sort();
    settings_files.dedup();

    let mut scan = ProjectScan::default();
    for path in settings_files {
        match read_config(&path) {
            Ok(config) => {
                let tools = allowed_standard_tools(&config);
                if !tools.is_empty() {
                    scan.planned.push(ToolsInFile { path, tools });
                }
            }
            Err(_) => scan.unreadable.push(path),
        }
    }
    scan
}

/// The strings in a config's `permissions.<list>` array (`allow`, `deny`);
/// empty when it is missing or not an array.
fn permission_list(config: &Value, list: &str) -> Vec<String> {
    config
        .pointer(&format!("/permissions/{list}"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

/// The standard tools in `items`, in `CLAUDE_CODE_STANDARD_TOOLS` order.
fn standard_tools_in(items: &[String]) -> Vec<String> {
    CLAUDE_CODE_STANDARD_TOOLS
        .iter()
        .filter(|tool| items.iter().any(|i| i == *tool))
        .map(|t| t.to_string())
        .collect()
}

/// The standard tools in a config's `permissions.allow` list.
fn allowed_standard_tools(config: &Value) -> Vec<String> {
    standard_tools_in(&permission_list(config, "allow"))
}

/// Remove the standard tools from the allow list of each project file the
/// plan listed, recording each removal so `reset` can put it back. Returns
/// whether every write succeeded.
fn remove_from_project_allow_lists(files: &[ToolsInFile], log: &LogCtx) -> bool {
    let mut ok = true;
    for ToolsInFile { path, .. } in files {
        let shown = ui::one_line(&display_path(path));
        let Ok(mut config) = read_config(path) else {
            // Listed in the plan, so not making the change is a failure.
            ok = false;
            ui::sub_error(&format!(
                "{shown} can no longer be read or parsed: left untouched"
            ));
            continue;
        };
        let before = config.clone();
        let mut changed = false;
        let Some((msg, removed)) = remove_from_allow_list_quiet(&mut config, &mut changed) else {
            continue; // changed since the scan: nothing to remove now
        };
        match write_logged(path, &before, &config, log) {
            Ok(()) => {
                config::add_managed_allow_removal(path, &removed);
                ui::sub_success(&format!("{msg} in {shown}"));
            }
            Err(e) => {
                ok = false;
                ui::sub_error(&format!("Failed to write {shown}: {e}"));
            }
        }
    }
    ok
}

/// Recursively find `.claude/settings.local.json` files.
fn find_claude_settings(
    dir: &std::path::Path,
    results: &mut Vec<PathBuf>,
    depth: usize,
    max_depth: usize,
) {
    if depth > max_depth {
        return;
    }
    let candidate = dir.join(".claude/settings.local.json");
    if candidate.is_file() {
        results.push(candidate);
    }
    if depth < max_depth
        && let Ok(entries) = fs::read_dir(dir)
    {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                // Skip hidden dirs (except .claude which we handle above),
                // node_modules, and other noise
                let name = entry.file_name();
                let name_str = name.to_string_lossy();
                if name_str.starts_with('.')
                    || name_str == "node_modules"
                    || name_str == "target"
                    || name_str == "vendor"
                {
                    continue;
                }
                find_claude_settings(&path, results, depth + 1, max_depth);
            }
        }
    }
}

/// Like `remove_from_allow_list` but without printing — returns a message
/// and the removed tools if changes were made (caller prints and records
/// after confirming the write).
fn remove_from_allow_list_quiet(
    config: &mut Value,
    changed: &mut bool,
) -> Option<(String, Vec<String>)> {
    let allow_list = permission_list(config, "allow");
    let found = standard_tools_in(&allow_list);

    if !found.is_empty() {
        let filtered: Vec<String> = allow_list
            .into_iter()
            .filter(|a| !CLAUDE_CODE_STANDARD_TOOLS.contains(&a.as_str()))
            .collect();
        if filtered.is_empty() {
            if let Some(perms) = config
                .get_mut("permissions")
                .and_then(|v| v.as_object_mut())
            {
                perms.remove("allow");
                if perms.is_empty()
                    && let Some(obj) = config.as_object_mut()
                {
                    obj.remove("permissions");
                }
            }
        } else {
            config["permissions"]["allow"] = json!(filtered);
        }
        *changed = true;
        Some((
            format!("Removed {} from allow list", found.join(", ")),
            found,
        ))
    } else {
        None
    }
}

/// Deny OpenCode's built-in search tools. Returns whether it added a deny
/// (the caller records that once the file is written).
fn disable_opencode_standard_tools(config: &mut Value, changed: &mut bool) -> bool {
    let already_denied: Vec<&&str> = OPENCODE_STANDARD_TOOLS
        .iter()
        .filter(|tool| {
            config
                .pointer(&format!("/permission/{}", tool))
                .and_then(|v| v.as_str())
                == Some("deny")
        })
        .collect();

    if already_denied.len() == OPENCODE_STANDARD_TOOLS.len() {
        ui::sub_done(&format!(
            "Standard tools already disabled: {}",
            OPENCODE_STANDARD_TOOLS.join(", ")
        ));
        false
    } else {
        let mut missing = Vec::new();
        ensure_object(config, "permission");
        for tool in OPENCODE_STANDARD_TOOLS {
            let current = config
                .pointer(&format!("/permission/{}", tool))
                .and_then(|v| v.as_str());
            if current != Some("deny") {
                config["permission"][*tool] = json!("deny");
                missing.push(*tool);
            }
        }
        *changed = true;
        ui::sub_success(&format!("Disabled standard tools: {}", missing.join(", ")));
        true
    }
}

/// Undo configure's denies for Claude Code. Returns whether every write
/// succeeded (on a failure the record is kept, so a re-run can restore).
fn restore_standard_tools(
    config: &mut Value,
    changed: &mut bool,
    plan: &ClaudeResetPlan,
    log: &LogCtx,
) -> bool {
    // Legacy cleanup: old versions wrote denies into ~/.claude.json too.
    if plan.legacy_denies {
        let mut legacy_changed = false;
        remove_from_deny_list(config, &mut legacy_changed, CLAUDE_CODE_STANDARD_TOOLS);
        if legacy_changed {
            *changed = true;
            ui::sub_success("Removed legacy deny entries from .claude.json");
        }
    }

    // settings.json: remove only the denies the plan listed: the ones
    // configure recorded as its own (all of them for pre-record configs)
    // that were there when the plan was made.
    let tools: Vec<&str> = plan.denies.iter().map(String::as_str).collect();

    if tools.is_empty() {
        ui::sub_done("Standard tools were not disabled by configure — leaving them as-is");
    } else if let Some(settings_path) = claude_code_settings_path() {
        let Some(mut settings) =
            read_config_for_write(&settings_path, "Standard tools may still be disabled")
        else {
            return false; // keep the record so a re-run can still restore
        };
        let before = settings.clone();
        let mut settings_changed = false;
        remove_from_deny_list(&mut settings, &mut settings_changed, &tools);
        if settings_changed {
            match write_logged(&settings_path, &before, &settings, log) {
                Ok(()) => {
                    ui::sub_success(&format!("Re-enabled standard tools: {}", tools.join(", ")));
                }
                Err(e) => {
                    ui::sub_error(&format!(
                        "Failed to write {}: {}",
                        settings_path.display(),
                        e
                    ));
                    return false; // keep the record
                }
            }
        } else {
            ui::sub_done("Standard tools were not disabled");
        }
    }
    // Nothing left to undo here. `[]`, not no record: no record means
    // "remove both", which a retried reset would apply to the user's denies.
    config::set_managed_deny_tools(&[]);
    true
}

/// Add `tools` back to a config's `permissions.allow` list. Returns the
/// tools that were missing (and are now added).
fn add_to_allow_list(config: &mut Value, tools: &[String]) -> Vec<String> {
    if !config.is_object() {
        *config = json!({});
    }
    ensure_object(config, "permissions");
    let perms = &mut config["permissions"];
    if !perms["allow"].is_array() {
        perms["allow"] = json!([]);
    }
    let allow = perms["allow"].as_array_mut().expect("just made an array");
    let mut added = Vec::new();
    for t in tools {
        if !allow.iter().any(|a| a.as_str() == Some(t)) {
            allow.push(json!(t));
            added.push(t.clone());
        }
    }
    added
}

/// Put back the allow entries configure-mcp removed. The client config
/// `main` is already in memory as `config` (the caller writes it); every
/// other file is read and written here. A file that is gone (a deleted
/// project) is skipped with a warning and forgotten; one that can't be read
/// or parsed, or a failed write, keeps its record (a re-run can retry) and
/// fails the reset. Returns whether every other file was restored, and
/// whether `main` had a record (the caller forgets it once `config` is
/// written).
fn restore_allow_lists(
    main: &Path,
    config: &mut Value,
    changed: &mut bool,
    plan: &ClaudeResetPlan,
    log: &LogCtx,
) -> (bool, bool) {
    let mut ok = true;
    let mut main_restored = false;
    // Only the files the plan listed; any other record waits for a reset
    // that shows it.
    for ToolsInFile { path, tools } in &plan.allows {
        let (path, tools) = (path.clone(), tools.clone());
        let shown = ui::one_line(&display_path(&path));
        if path == main && !main.exists() {
            ui::sub_warning(&format!(
                "{shown} is gone — could not re-allow {}",
                tools.join(", ")
            ));
            config::remove_managed_allow_removal(&path);
            continue;
        }
        if path == main {
            let added = add_to_allow_list(config, &tools);
            if !added.is_empty() {
                *changed = true;
                ui::sub_success(&format!("Re-allowed {} in {shown}", added.join(", ")));
            }
            main_restored = true;
            continue;
        }
        if !path.is_file() {
            ui::sub_warning(&format!(
                "{shown} is gone — could not re-allow {}",
                tools.join(", ")
            ));
            config::remove_managed_allow_removal(&path);
            continue;
        }
        let Ok(mut settings) = read_config(&path) else {
            // Keep the record: once the file is fixed, reset can retry.
            ok = false;
            ui::sub_error(&format!(
                "{shown} can't be read or parsed: could not re-allow {}. Fix it and run reset again",
                tools.join(", ")
            ));
            continue;
        };
        let before = settings.clone();
        let added = add_to_allow_list(&mut settings, &tools);
        if added.is_empty() {
            config::remove_managed_allow_removal(&path);
            continue;
        }
        match write_logged(&path, &before, &settings, log) {
            Ok(()) => {
                config::remove_managed_allow_removal(&path);
                ui::sub_success(&format!("Re-allowed {} in {shown}", added.join(", ")));
            }
            Err(e) => {
                ok = false;
                ui::sub_error(&format!("Failed to write {shown}: {e}"));
            }
        }
    }
    (ok, main_restored)
}

/// Remove the given tools from a `permissions.deny` list.
fn remove_from_deny_list(config: &mut Value, changed: &mut bool, tools: &[&str]) {
    let deny_list = config
        .pointer("/permissions/deny")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    let had_tools = tools
        .iter()
        .any(|tool| deny_list.iter().any(|d| d == *tool));

    if had_tools {
        let filtered: Vec<String> = deny_list
            .into_iter()
            .filter(|d| !tools.contains(&d.as_str()))
            .collect();
        if filtered.is_empty() {
            if let Some(perms) = config
                .get_mut("permissions")
                .and_then(|v| v.as_object_mut())
            {
                perms.remove("deny");
                if perms.is_empty()
                    && let Some(obj) = config.as_object_mut()
                {
                    obj.remove("permissions");
                }
            }
        } else {
            config["permissions"]["deny"] = json!(filtered);
        }
        *changed = true;
    }
}

fn restore_opencode_standard_tools(config: &mut Value, changed: &mut bool) {
    let had_tools = OPENCODE_STANDARD_TOOLS.iter().any(|tool| {
        config
            .pointer(&format!("/permission/{}", tool))
            .and_then(|v| v.as_str())
            == Some("deny")
    });

    if had_tools {
        for tool in OPENCODE_STANDARD_TOOLS {
            if let Some(perms) = config.get_mut("permission").and_then(|v| v.as_object_mut()) {
                perms.remove(*tool);
                if perms.is_empty()
                    && let Some(obj) = config.as_object_mut()
                {
                    obj.remove("permission");
                }
            }
        }
        *changed = true;
        ui::sub_success(&format!(
            "Re-enabled standard tools: {}",
            OPENCODE_STANDARD_TOOLS.join(", ")
        ));
    } else {
        ui::sub_done("Standard tools were not disabled");
    }
}

// ── Codex Apps cache ────────────────────────────────────────────────

fn has_codex_apps_cache() -> bool {
    let cache_dir = match crate::config::home_dir() {
        Some(h) => h.join(".codex/cache/codex_apps_tools"),
        None => return false,
    };
    if !cache_dir.is_dir() {
        return false;
    }
    if let Ok(entries) = fs::read_dir(&cache_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            if let Ok(content) = fs::read_to_string(&path)
                && content.to_lowercase().contains("keenable")
            {
                return true;
            }
        }
    }
    false
}

fn clean_codex_apps_cache() {
    let cache_dir = match crate::config::home_dir() {
        Some(h) => h.join(".codex/cache/codex_apps_tools"),
        None => return,
    };
    if !cache_dir.is_dir() {
        return;
    }

    let mut removed = 0u32;
    if let Ok(entries) = fs::read_dir(&cache_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            if let Ok(content) = fs::read_to_string(&path)
                && content.to_lowercase().contains("keenable")
                && fs::remove_file(&path).is_ok()
            {
                removed += 1;
            }
        }
    }

    if removed > 0 {
        ui::sub_success(&format!(
            "Removed {} Codex Apps cached tool file(s)",
            removed
        ));
    } else {
        ui::sub_done("No Codex Apps cached tools to remove");
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::path::Path;

    /// A fresh directory under the system temp dir, removed when dropped.
    pub(crate) struct TempDir(pub(crate) PathBuf);

    impl TempDir {
        /// Creates a new directory with `create_dir`, which fails if the path
        /// exists, so the guard only ever deletes a directory it made.
        pub(crate) fn new(name: &str) -> Self {
            static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            loop {
                let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let dir = std::env::temp_dir().join(format!(
                    "keenable-mcp-common-{}-{}-{}-{}",
                    std::process::id(),
                    name,
                    nanos,
                    n
                ));
                match fs::create_dir(&dir) {
                    Ok(()) => return TempDir(dir),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(e) => panic!("create {}: {e}", dir.display()),
                }
            }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn write(path: &Path, content: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn ide_at(flag: &str, config_path: PathBuf) -> IDEDef {
        let mut ide = all_ides().into_iter().find(|i| i.flag == flag).unwrap();
        ide.config_path = config_path;
        ide
    }

    // ── Claude Code deny list ───────────────────────────────────────

    #[test]
    fn transport_problems_never_quote_an_unknown_type() {
        let ide = |flag: &str| {
            crate::commands::ide::all_ides()
                .into_iter()
                .find(|i| i.flag == flag)
                .unwrap()
        };
        let cursor = ide("cursor");
        // Cursor loads no type and "http"; it skips "streamable-http".
        assert_eq!(transport_problem(&cursor, None, None), None);
        assert_eq!(transport_problem(&cursor, Some(&json!("http")), None), None);
        assert_eq!(
            transport_problem(&cursor, Some(&json!("streamable-http")), None).as_deref(),
            Some("\"streamable-http\"")
        );
        // Other values are labelled, never echoed.
        for bad in [
            json!({"X-API-Key": "keen_SENTINEL"}),
            json!("keen_SENTINEL"),
            json!("a\u{1b}[31m"),
        ] {
            let label = transport_problem(&cursor, Some(&bad), None).unwrap();
            assert_eq!(label, "invalid", "{bad}");
        }
        let claude = ide("claude-code");
        assert_eq!(
            transport_problem(&claude, Some(&json!("http")), Some(&json!("http"))),
            None
        );
        assert_eq!(
            transport_problem(&claude, None, Some(&json!("http"))).as_deref(),
            Some("missing")
        );
        // Claude Code documents "streamable-http" as an alias of "http".
        assert_eq!(
            transport_problem(
                &claude,
                Some(&json!("streamable-http")),
                Some(&json!("http"))
            ),
            None
        );
        assert_eq!(
            transport_problem(&claude, Some(&json!("sse")), Some(&json!("http"))).as_deref(),
            Some("\"sse\"")
        );
    }

    #[test]
    fn cursor_takes_stdio_for_a_command_and_http_or_sse_for_a_url() {
        let url = |t: Value| cursor_rejected("x", &json!({"url": "u", "type": t}));
        let cmd = |t: Value| cursor_rejected("x", &json!({"command": "c", "type": t}));
        for t in ["http", "sse"] {
            assert_eq!(url(json!(t)), None, "{t}");
            assert_eq!(
                cmd(json!(t)).map(|r| r.shape),
                Some(EntryShape::Command),
                "{t}"
            );
        }
        assert_eq!(cmd(json!("stdio")), None);
        assert_eq!(url(json!("stdio")).map(|r| r.shape), Some(EntryShape::Url));
        for t in [
            "streamable-http",
            "streamableHttp",
            "streamable_http",
            "Streamable-HTTP",
        ] {
            assert_eq!(url(json!(t)).map(|r| r.streamable), Some(true), "{t}");
        }
        for t in [json!("remote"), json!("ws"), json!(1), json!({})] {
            assert_eq!(url(t.clone()).map(|r| r.streamable), Some(false), "{t}");
        }
        assert_eq!(cursor_rejected("x", &json!({"url": "u"})), None);
        // A null or blank command doesn't make a url entry a command one.
        let null_cmd = json!({"command": null, "url": "u", "type": "streamable-http"});
        assert_eq!(
            cursor_rejected("x", &null_cmd).map(|r| (r.shape, r.streamable)),
            Some((EntryShape::Url, true))
        );
        let blank_cmd = json!({"command": " ", "url": "u", "type": "stdio"});
        assert_eq!(
            cursor_rejected("x", &blank_cmd).map(|r| r.shape),
            Some(EntryShape::Url)
        );
        // The fix follows the entry's shape; a rejected value is never echoed.
        let r = |name: &str, streamable, shape| RejectedSibling {
            name: name.into(),
            streamable,
            shape,
        };
        let fix = rejected_siblings_fix(
            &[
                r("a", true, EntryShape::Url),
                r("b", false, EntryShape::Url),
                r("c", false, EntryShape::Command),
                r("d", false, EntryShape::Unknown),
            ],
            std::path::Path::new("/h/.cursor/mcp.json"),
        );
        assert_eq!(
            fix,
            "In /h/.cursor/mcp.json, set \"type\" on a to \"http\"; set \"type\" on b to \"http\" or \"sse\"; set \"type\" on c to \"stdio\"; set \"type\" on d to one Grok Build accepts (\"http\" or \"sse\" for a url, \"stdio\" for a command)"
        );
    }

    #[test]
    fn hand_edits_and_other_search_mcps_need_no_configure() {
        let cursor = crate::commands::ide::all_ides()
            .into_iter()
            .find(|i| i.flag == "cursor")
            .unwrap();
        let config = json!({"mcpServers": {
            "keenable": build_keenable_entry(&cursor, None),
            "tavily": {"url": "https://example.com/mcp", "type": "remote"},
        }});
        let status = product_status_of(&cursor, &config, None);
        let kinds: Vec<IssueKind> = classified_issues(&cursor, &status)
            .iter()
            .map(|i| i.kind)
            .collect();
        assert_eq!(kinds, [IssueKind::HandEdit, IssueKind::Advisory]);
        assert!(!needs_configure(&cursor, &status));
        assert!(needs_configure(
            &cursor,
            &product_status_of(&cursor, &json!({}), None)
        ));
    }

    #[test]
    fn all_is_offered_only_when_no_detected_client_keeps_its_tools() {
        assert!(configure_commands(&[], true).is_empty());
        assert_eq!(
            configure_commands(&[("cursor", false), ("codex", false)], false),
            ["keenable configure-mcp --all"]
        );
        // A healthy client keeping its tools: --all would turn them off.
        assert_eq!(
            configure_commands(&[("cursor", false), ("codex", false)], true),
            [
                "keenable configure-mcp --cursor",
                "keenable configure-mcp --codex"
            ]
        );
        assert_eq!(
            configure_commands(&[("claude-code", true)], true),
            ["keenable configure-mcp --claude-code --keep-builtin-tools"]
        );
    }

    #[test]
    fn the_repair_command_keeps_a_recorded_keep_builtin_tools() {
        assert_eq!(
            configure_command("claude-code", true),
            "keenable configure-mcp --claude-code --keep-builtin-tools"
        );
        assert_eq!(
            configure_command("cursor", false),
            "keenable configure-mcp --cursor"
        );
    }

    #[test]
    fn a_rejected_cursor_sibling_is_reported_by_name() {
        let cursor = crate::commands::ide::all_ides()
            .into_iter()
            .find(|i| i.flag == "cursor")
            .unwrap();
        let config = json!({"mcpServers": {
            "keenable": build_keenable_entry(&cursor, None),
            "other": {"type": "streamable-http", "url": "https://example.com/mcp"},
            "fine": {"type": "http", "url": "https://example.com/mcp"},
        }});
        let status = product_status_of(&cursor, &config, None);
        assert_eq!(status.outdated_transport, None);
        assert_eq!(
            status.rejected_siblings,
            [RejectedSibling {
                name: "other".into(),
                streamable: true,
                shape: EntryShape::Url
            }]
        );
        let issues = status_issues(&cursor, &status);
        assert!(
            issues.iter().any(
                |i| i.contains("while other has a transport type it rejects")
                    && i.contains("set \"type\" on other to \"http\"")
            ),
            "{issues:?}"
        );
        // A duplicate Keenable entry is removed by configure: not a hand edit.
        let dup = json!({"mcpServers": {
            "keenable": build_keenable_entry(&cursor, None),
            "old-keen": {"type": "streamable-http", "url": extract_url(&build_keenable_entry(&cursor, None)).unwrap()},
        }});
        let status = product_status_of(&cursor, &dup, None);
        assert_eq!(status.duplicate_entries, ["old-keen"]);
        assert!(status.rejected_siblings.is_empty());
        // Other clients don't drop a file over a sibling's type.
        let claude = crate::commands::ide::all_ides()
            .into_iter()
            .find(|i| i.flag == "claude-code")
            .unwrap();
        assert!(
            product_status_of(&claude, &config, None)
                .rejected_siblings
                .is_empty()
        );
    }

    #[test]
    fn deny_round_trip_keeps_user_denies_and_other_keys() {
        let original = json!({
            "theme": "dark",
            "permissions": { "deny": ["Bash(rm:*)"], "allow": ["Read"] }
        });
        let mut config = original.clone();
        let mut changed = false;

        let (_, added) = add_deny_to_settings_quiet(&mut config, &mut changed).unwrap();
        assert!(changed);
        assert_eq!(added, vec!["WebSearch", "WebFetch"]);
        assert_eq!(
            config["permissions"]["deny"],
            json!(["Bash(rm:*)", "WebSearch", "WebFetch"])
        );

        let added: Vec<&str> = added.iter().map(String::as_str).collect();
        let mut changed = false;
        remove_from_deny_list(&mut config, &mut changed, &added);
        assert!(changed);
        assert_eq!(config, original);
    }

    #[test]
    fn deny_add_is_idempotent() {
        let mut config = json!({});
        let mut changed = false;
        add_deny_to_settings_quiet(&mut config, &mut changed);
        let once = config.clone();

        let mut changed = false;
        assert!(add_deny_to_settings_quiet(&mut config, &mut changed).is_none());
        assert!(!changed);
        assert_eq!(config, once);
    }

    #[test]
    fn deny_add_records_only_the_tools_it_added() {
        // A deny the user set must not be recorded as ours, or reset would
        // remove it.
        let mut config = json!({ "permissions": { "deny": ["WebSearch"] } });
        let mut changed = false;
        let (_, added) = add_deny_to_settings_quiet(&mut config, &mut changed).unwrap();
        assert_eq!(added, vec!["WebFetch"]);
        assert_eq!(
            config["permissions"]["deny"],
            json!(["WebSearch", "WebFetch"])
        );
    }

    #[test]
    fn deny_add_survives_hand_edited_permissions() {
        let mut config = json!({ "permissions": "oops" });
        let mut changed = false;
        add_deny_to_settings_quiet(&mut config, &mut changed).unwrap();
        assert_eq!(
            config["permissions"]["deny"],
            json!(["WebSearch", "WebFetch"])
        );
    }

    #[test]
    fn deny_remove_drops_only_the_given_tools() {
        let mut config = json!({ "permissions": { "deny": ["WebSearch", "WebFetch"] } });
        let mut changed = false;
        remove_from_deny_list(&mut config, &mut changed, &["WebFetch"]);
        assert!(changed);
        assert_eq!(config, json!({ "permissions": { "deny": ["WebSearch"] } }));
    }

    #[test]
    fn deny_remove_cleans_up_empty_containers_only() {
        let mut config = json!({ "permissions": { "deny": ["WebSearch", "WebFetch"] } });
        let mut changed = false;
        remove_from_deny_list(&mut config, &mut changed, CLAUDE_CODE_STANDARD_TOOLS);
        assert_eq!(config, json!({}));

        let mut config = json!({ "permissions": { "deny": ["WebSearch"], "allow": ["Read"] } });
        remove_from_deny_list(&mut config, &mut changed, CLAUDE_CODE_STANDARD_TOOLS);
        assert_eq!(config, json!({ "permissions": { "allow": ["Read"] } }));
    }

    #[test]
    fn deny_remove_leaves_unrelated_configs_alone() {
        for original in [
            json!({}),
            json!({ "permissions": { "deny": ["Bash(rm:*)"] } }),
            json!({ "permissions": { "deny": "WebSearch" } }),
            json!({ "permissions": [] }),
            json!(["not", "an", "object"]),
        ] {
            let mut config = original.clone();
            let mut changed = false;
            remove_from_deny_list(&mut config, &mut changed, CLAUDE_CODE_STANDARD_TOOLS);
            assert!(!changed, "{original}");
            assert_eq!(config, original);
        }
    }

    // ── Claude Code allow list ──────────────────────────────────────

    #[test]
    fn allow_add_restores_entries_without_duplicates() {
        let mut config = json!({ "model": "x" });
        let tools = vec!["WebFetch".to_string()];
        assert_eq!(add_to_allow_list(&mut config, &tools), tools);
        assert_eq!(
            config,
            json!({ "model": "x", "permissions": { "allow": ["WebFetch"] } })
        );
        assert!(add_to_allow_list(&mut config, &tools).is_empty());
        assert_eq!(config["permissions"]["allow"], json!(["WebFetch"]));
    }

    #[test]
    fn allow_remove_keeps_the_users_own_entries() {
        let mut config =
            json!({ "permissions": { "allow": ["WebSearch", "Bash(ls)", "WebFetch"] } });
        let mut changed = false;
        let (msg, removed) = remove_from_allow_list_quiet(&mut config, &mut changed).unwrap();
        assert!(changed);
        assert_eq!(msg, "Removed WebSearch, WebFetch from allow list");
        assert_eq!(removed, ["WebSearch", "WebFetch"]);
        assert_eq!(config, json!({ "permissions": { "allow": ["Bash(ls)"] } }));
    }

    #[test]
    fn allow_remove_cleans_up_empty_containers_only() {
        let mut config = json!({ "permissions": { "allow": ["WebFetch"] }, "model": "x" });
        let mut changed = false;
        remove_from_allow_list_quiet(&mut config, &mut changed);
        assert_eq!(config, json!({ "model": "x" }));

        let mut config = json!({ "permissions": { "allow": ["WebFetch"], "deny": ["Bash"] } });
        remove_from_allow_list_quiet(&mut config, &mut changed);
        assert_eq!(config, json!({ "permissions": { "deny": ["Bash"] } }));
    }

    #[test]
    fn allow_remove_without_standard_tools_changes_nothing() {
        for original in [
            json!({}),
            json!({ "permissions": { "allow": ["Read"] } }),
            json!({ "permissions": { "allow": "WebSearch" } }),
        ] {
            let mut config = original.clone();
            let mut changed = false;
            assert!(remove_from_allow_list_quiet(&mut config, &mut changed).is_none());
            assert!(!changed);
            assert_eq!(config, original);
        }
    }

    #[test]
    fn allow_remove_printing_and_quiet_variants_agree() {
        let original = json!({ "permissions": { "allow": ["WebSearch", "Read"] } });
        let mut quiet = original.clone();
        let mut printing = original.clone();
        let (mut c1, mut c2) = (false, false);
        remove_from_allow_list_quiet(&mut quiet, &mut c1);
        remove_from_allow_list(&mut printing, &mut c2);
        assert_eq!(quiet, printing);
        assert_eq!(c1, c2);
    }

    // ── OpenCode ────────────────────────────────────────────────────

    #[test]
    fn opencode_round_trip_keeps_other_permissions() {
        let original = json!({ "permission": { "bash": "ask" }, "model": "x" });
        let mut config = original.clone();
        let mut changed = false;
        disable_opencode_standard_tools(&mut config, &mut changed);
        assert!(changed);
        assert_eq!(config["permission"]["websearch"], json!("deny"));
        assert_eq!(config["permission"]["bash"], json!("ask"));

        let mut changed = false;
        restore_opencode_standard_tools(&mut config, &mut changed);
        assert!(changed);
        assert_eq!(config, original);
    }

    #[test]
    fn opencode_round_trip_from_empty_leaves_no_permission_key() {
        let mut config = json!({});
        let mut changed = false;
        disable_opencode_standard_tools(&mut config, &mut changed);
        restore_opencode_standard_tools(&mut config, &mut changed);
        assert_eq!(config, json!({}));
    }

    #[test]
    fn opencode_disable_is_idempotent() {
        let mut config = json!({});
        let mut changed = false;
        disable_opencode_standard_tools(&mut config, &mut changed);
        let once = config.clone();

        let mut changed = false;
        disable_opencode_standard_tools(&mut config, &mut changed);
        assert!(!changed);
        assert_eq!(config, once);
    }

    #[test]
    fn opencode_restore_without_denies_changes_nothing() {
        let original = json!({ "permission": { "websearch": "ask" } });
        let mut config = original.clone();
        let mut changed = false;
        restore_opencode_standard_tools(&mut config, &mut changed);
        assert!(!changed);
        assert_eq!(config, original);
    }

    // ── Config files ────────────────────────────────────────────────

    #[test]
    fn read_for_write_refuses_an_unparseable_file_and_leaves_it() {
        let dir = TempDir::new("read-for-write");
        let path = dir.0.join("settings.json");
        write(&path, "{ not json");
        assert!(read_config_for_write(&path, "test").is_none());
        assert_eq!(fs::read_to_string(&path).unwrap(), "{ not json");
    }

    #[test]
    fn read_for_write_reads_a_valid_or_missing_file() {
        let dir = TempDir::new("read-for-write-ok");
        let path = dir.0.join("settings.json");
        assert_eq!(read_config_for_write(&path, "test"), Some(json!({})));

        write(&path, r#"{"theme":"dark"}"#);
        assert_eq!(
            read_config_for_write(&path, "test"),
            Some(json!({ "theme": "dark" }))
        );
    }

    #[test]
    fn keenable_entries_finds_named_and_renamed_entries_only() {
        let dir = TempDir::new("entries");
        let path = dir.0.join("mcp.json");
        // The `keenable` entry points elsewhere (a user's proxy): its name
        // alone must identify it. `my-search` is matched by its URL alone.
        let config = json!({
            "mcpServers": {
                "keenable": { "url": "https://proxy.example.com/mcp" },
                "my-search": { "url": mcp_url(), "headers": { "X-API-Key": "keen_x" } },
                "other": { "url": "https://example.com/mcp" }
            }
        });
        write(&path, &config.to_string());
        let ide = ide_at("cursor", path);

        let entries = keenable_entries(&ide);
        assert_eq!(entries.len(), 2);
        assert!(has_product_entry(&ide));
        assert!(
            entries
                .iter()
                .any(|e| extract_url(e).as_deref() == Some("https://proxy.example.com/mcp"))
        );
        assert!(
            entries
                .iter()
                .any(|e| extract_entry_api_key(e).as_deref() == Some("keen_x"))
        );
    }

    #[test]
    fn keenable_entries_is_empty_for_missing_foreign_or_broken_configs() {
        let dir = TempDir::new("entries-none");
        let path = dir.0.join("mcp.json");
        assert!(!has_product_entry(&ide_at("cursor", path.clone())));

        write(
            &path,
            r#"{"mcpServers":{"other":{"url":"https://example.com/mcp"}}}"#,
        );
        assert!(!has_product_entry(&ide_at("cursor", path.clone())));

        write(&path, r#"{"mcpServers":"oops"}"#);
        assert!(!has_product_entry(&ide_at("cursor", path.clone())));

        write(&path, "{ not json");
        assert!(!has_product_entry(&ide_at("cursor", path)));
    }

    #[test]
    fn find_claude_settings_skips_noise_dirs_and_respects_depth() {
        let dir = TempDir::new("find-settings");
        let root = &dir.0;
        let settings = ".claude/settings.local.json";
        let found_paths = [
            root.join(settings),
            root.join("app").join(settings),
            root.join("a/b/c").join(settings),
        ];
        let skipped_paths = [
            root.join("node_modules/pkg").join(settings),
            root.join("target/x").join(settings),
            root.join("vendor/x").join(settings),
            root.join(".hidden/x").join(settings),
            root.join("a/b/c/d").join(settings),
        ];
        for p in found_paths.iter().chain(&skipped_paths) {
            write(p, "{}");
        }

        let mut results = Vec::new();
        find_claude_settings(root, &mut results, 0, 3);
        results.sort();
        let mut expected = found_paths.to_vec();
        expected.sort();
        assert_eq!(results, expected);
    }

    #[test]
    fn ensure_object_replaces_only_non_objects() {
        let mut config = json!({ "a": { "keep": 1 }, "b": "oops", "c": [1] });
        for key in ["a", "b", "c", "d"] {
            ensure_object(&mut config, key);
        }
        assert_eq!(
            config,
            json!({ "a": { "keep": 1 }, "b": {}, "c": {}, "d": {} })
        );
    }

    #[test]
    fn verify_searches_production_with_one_result() {
        assert_eq!(
            verify_body(),
            json!({"query": "keenable", "max_results": 1})
        );
        assert_eq!(verify_url(true), "https://api.keenable.ai/v1/search");
        assert_eq!(
            verify_url(false),
            "https://api.keenable.ai/v1/search/public"
        );
    }
}
