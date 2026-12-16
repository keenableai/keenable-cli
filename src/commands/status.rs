//! `keenable status`: who the CLI calls the API as, at a glance (like
//! `gh auth status`). Reports where the key comes from, the key's user and
//! organization (`GET /v1/auth/user`) and the organization's balance
//! (`GET /v1/billing`). Both calls go direct, never through the daemon, and
//! only with a key: a key saved for another API base is reported, never sent.

use std::time::Duration;

use colored::Colorize;
use serde_json::{Value, json};

use crate::api::{self, ApiError, LOGIN_HINT};
use crate::commands::search::{handle_api_error, is_search_mode, key_override_or_exit};
use crate::config::{self, StoredKey};
use crate::constants::{API_URL_ENV, DEFAULT_API_BASE_URL};
use crate::output::{Output, print_machine};
use crate::ui;
use crate::update::current_version;

/// Timeout of each of the two calls: a status check should answer quickly.
const TIMEOUT: Duration = Duration::from_secs(10);

/// The start every Keenable API key has. Masked keys keep it, so a masked
/// key still reads as a Keenable key.
const KEY_PREFIX: &str = "keen_";

/// Where the key `status` reports comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeySource {
    /// `--api-key`.
    Flag,
    /// `KEENABLE_API_KEY`.
    Env,
    /// The key saved for this API base by `keenable login`.
    Config,
}

impl KeySource {
    /// The `key_source` value in JSON.
    fn as_str(self) -> &'static str {
        match self {
            KeySource::Flag => "flag",
            KeySource::Env => "env",
            KeySource::Config => "config",
        }
    }

    /// Where the key comes from, for people.
    pub(crate) fn shown(self) -> String {
        match self {
            KeySource::Flag => "--api-key".into(),
            KeySource::Env => "KEENABLE_API_KEY".into(),
            KeySource::Config => config::config_file_shown(),
        }
    }
}

/// The key `status` would use, the same way search and fetch pick it.
#[derive(Debug, PartialEq)]
pub(crate) enum Resolved {
    Key {
        key: String,
        source: KeySource,
    },
    /// Keys are saved only for other API bases: never sent here.
    OtherBase {
        saved_for: Vec<String>,
    },
    Keyless,
}

/// `override_key` is the `--api-key` / `KEENABLE_API_KEY` key (blank ones
/// already handled), `flag_given` whether `--api-key` was passed (the flag
/// wins over the env var), `stored` the saved key as seen from this base,
/// `saved_elsewhere` the other bases that have a saved key.
fn resolve(
    flag_given: bool,
    override_key: Option<String>,
    stored: StoredKey,
    saved_elsewhere: Vec<String>,
) -> Resolved {
    if let Some(key) = override_key {
        let source = if flag_given {
            KeySource::Flag
        } else {
            KeySource::Env
        };
        return Resolved::Key { key, source };
    }
    match stored {
        StoredKey::Usable(key) => Resolved::Key {
            key,
            source: KeySource::Config,
        },
        _ if !saved_elsewhere.is_empty() => Resolved::OtherBase {
            saved_for: saved_elsewhere,
        },
        _ => Resolved::Keyless,
    }
}

/// The key search and fetch would use against `base`, and the config it
/// came from (`Value::Null` when there is none to read). `override_key` is
/// the `--api-key` / `KEENABLE_API_KEY` key (blank ones already handled).
/// Without an override, no home directory or a config that can't be read
/// is an error, not "no key".
pub(crate) fn resolve_key(
    flag_given: bool,
    override_key: Option<String>,
    base: &str,
) -> Result<(Resolved, Value), Box<ApiError>> {
    let has_home = config::home_dir().is_some();
    if override_key.is_none() && !has_home {
        return Err(Box::new(ApiError::no_home()));
    }
    let cfg = match (has_home, override_key.is_some()) {
        (false, _) => Value::Null,
        (true, true) => config::get_config(),
        (true, false) => config::read_config_checked()
            .map_err(|(path, why)| Box::new(unreadable_config(&path, &why)))?,
    };
    let (stored, saved_elsewhere) = if override_key.is_some() {
        (StoredKey::None, Vec::new())
    } else {
        (
            config::stored_key_in(&cfg),
            config::bases_with_keys_other_than(&cfg, base),
        )
    };
    let resolved = resolve(flag_given, override_key, stored, saved_elsewhere);
    Ok((resolved, cfg))
}

/// `GET /v1/auth/user` with `key`: the user and organization, with any copy
/// of the key in the answer or the error masked. A 200 without `org_id` is
/// not a confirmed key.
pub(crate) async fn fetch_user(
    client: &reqwest::Client,
    base: &str,
    key: &str,
) -> Result<Value, Box<ApiError>> {
    match api::get_json_at(client, base, "/v1/auth/user", TIMEOUT).await {
        Ok(mut user) if text(&user["org_id"]).is_some() => {
            Scrubber::new(key).value(&mut user);
            Ok(user)
        }
        Ok(_) => Err(Box::new(unconfirmed_key())),
        Err(e) => Err(Box::new(redact(*e, key))),
    }
}

/// Replaces every copy of a key in text with the masked key: server text
/// (an error, a URL in an answer) that echoes the key must not print it.
pub(crate) struct Scrubber {
    key: String,
    masked: String,
}

impl Scrubber {
    pub(crate) fn new(key: &str) -> Self {
        let key = key.trim();
        Self {
            key: key.to_string(),
            masked: mask_key(key),
        }
    }

    pub(crate) fn text(&self, text: &mut String) {
        if !self.key.is_empty() && text.contains(&self.key) {
            *text = text.replace(&self.key, &self.masked);
        }
    }

    /// Every string in `value`, object keys included.
    fn value(&self, value: &mut Value) {
        match value {
            Value::String(text) => self.text(text),
            Value::Array(items) => items.iter_mut().for_each(|v| self.value(v)),
            Value::Object(map) => {
                if !self.key.is_empty() && map.keys().any(|k| k.contains(&self.key)) {
                    *map = std::mem::take(map)
                        .into_iter()
                        .map(|(mut k, v)| {
                            self.text(&mut k);
                            (k, v)
                        })
                        .collect();
                }
                map.values_mut().for_each(|v| self.value(v));
            }
            _ => {}
        }
    }
}

/// `err` with every copy of `key` in its text masked.
pub(crate) fn redact(mut err: ApiError, key: &str) -> ApiError {
    let scrubber = Scrubber::new(key);
    let scrub = |text: &mut String| scrubber.text(text);
    scrub(&mut err.error);
    for text in [
        &mut err.error_type,
        &mut err.code,
        &mut err.message,
        &mut err.fix,
        &mut err.docs_url,
        &mut err.rate_limit_reset,
        &mut err.request_id,
        &mut err.transport_hint,
        &mut err.server_billing_url,
    ]
    .into_iter()
    .flatten()
    {
        scrub(text);
    }
    err.chain.iter_mut().for_each(scrub);
    err
}

/// The error when the config can't be read: its key, if any, is unknown.
pub(crate) fn unreadable_config(path: &std::path::Path, why: &str) -> ApiError {
    ApiError {
        error: "Could not read the config".into(),
        message: Some(format!("{}: {why}", path.display())),
        transport_hint: Some("Fix the file, or delete it and run `keenable login` again.".into()),
        ..Default::default()
    }
}

/// The error when `/v1/auth/user` answers without an organization: the
/// address is not the Keenable API, and the key was not confirmed.
fn unconfirmed_key() -> ApiError {
    ApiError {
        error: "Unexpected answer from the API".into(),
        message: Some(
            "GET /v1/auth/user answered without an organization, so the key was not confirmed"
                .into(),
        ),
        transport_hint: Some(format!(
            "Check that {API_URL_ENV} points at the Keenable API (unset, it is {DEFAULT_API_BASE_URL})."
        )),
        ..Default::default()
    }
}

/// `key` safe to show: the `keen_` prefix (when the key has it) and the
/// last 4 characters, e.g. `keen_…wxyz`. A key too short to hide most of
/// it shows no characters of its own at all.
pub(crate) fn mask_key(key: &str) -> String {
    let key = key.trim();
    let (prefix, rest) = match key.strip_prefix(KEY_PREFIX) {
        Some(rest) => (KEY_PREFIX, rest),
        None => ("", key),
    };
    let chars: Vec<char> = rest.chars().collect();
    if chars.len() < 12 {
        return format!("{prefix}…");
    }
    let last4: String = chars[chars.len() - 4..].iter().collect();
    format!("{prefix}…{last4}")
}

/// A string field of an API answer: `None` when missing, null or blank.
fn text(v: &Value) -> Option<&str> {
    v.as_str().map(str::trim).filter(|s| !s.is_empty())
}

/// `account.balance.available` of a billing answer, as
/// `{available: <amount_decimal>, currency}`; None when it has none.
fn balance_of(billing: &Value) -> Option<Value> {
    let money = &billing["account"]["balance"]["available"];
    let available = match (text(&money["amount_decimal"]), &money["amount"]) {
        (Some(decimal), _) => decimal.to_string(),
        (None, Value::Number(n)) => n.to_string(),
        _ => return None,
    };
    Some(json!({
        "available": available,
        "currency": text(&money["currency"]).unwrap_or("usd"),
    }))
}

/// A balance for people: `$12.34` in US dollars (an amount under a cent
/// keeps its digits rather than reading as `$0.00`), else the amount and
/// its currency.
fn money_shown(balance: &Value) -> String {
    let decimal = balance["available"].as_str().unwrap_or_default();
    let currency = balance["currency"].as_str().unwrap_or("usd");
    let parsed = decimal.parse::<f64>().ok().filter(|n| n.is_finite());
    match parsed {
        Some(n) if currency.eq_ignore_ascii_case("usd") => {
            let sign = if n < 0.0 { "-" } else { "" };
            let abs = n.abs();
            if abs != 0.0 && abs < 0.01 {
                format!("{sign}${}", decimal.trim_start_matches('-'))
            } else {
                format!("{sign}${abs:.2}")
            }
        }
        _ => ui::one_line(&format!("{decimal} {}", currency.to_uppercase())),
    }
}

/// The search mode the config sets under `key` (`default_search_mode` or
/// `forced_search_mode`), when it is one search accepts (`standard` is the
/// legacy name of `realtime`); search ignores any other value.
fn mode_of(cfg: &Value, key: &str) -> Option<String> {
    cfg[key]
        .as_str()
        .filter(|m| is_search_mode(m))
        .map(str::to_string)
}

/// The two search-mode settings of the config.
struct Modes {
    default: Option<String>,
    /// Wins over `--mode` and `default_search_mode` on every search.
    forced: Option<String>,
}

impl Modes {
    fn of(cfg: &Value) -> Self {
        Self {
            default: mode_of(cfg, "default_search_mode"),
            forced: mode_of(cfg, "forced_search_mode"),
        }
    }

    fn insert_into(&self, data: &mut serde_json::Map<String, Value>) {
        data.insert("default_search_mode".into(), json!(self.default));
        data.insert("forced_search_mode".into(), json!(self.forced));
    }

    /// The mode line for people: what search will send.
    fn line(&self) -> String {
        match (&self.forced, &self.default) {
            (Some(forced), _) => {
                format!("Search mode: {forced} (forced in keenable config; --mode is ignored)")
            }
            (None, Some(default)) => format!("Default mode: {default}"),
            (None, None) => "Default mode: not set (the server's default applies)".into(),
        }
    }
}

/// The JSON of a key that works. `balance` is `balance_of` the billing
/// answer, `billing_url` its `account.billing_url`.
fn authenticated_json(
    source: KeySource,
    key: &str,
    base: &str,
    user: &Value,
    balance: Option<&Value>,
    billing_url: Option<&str>,
    modes: &Modes,
) -> Value {
    let mut data = serde_json::Map::new();
    data.insert("authenticated".into(), json!(true));
    data.insert("key_source".into(), json!(source.as_str()));
    data.insert("key".into(), json!(mask_key(key)));
    data.insert("api_url".into(), json!(base));
    data.insert(
        "user".into(),
        json!({"email": user["email"], "display_name": user["display_name"]}),
    );
    data.insert(
        "org".into(),
        json!({"id": user["org_id"], "name": user["org_name"]}),
    );
    data.insert("balance".into(), json!(balance));
    data.insert("billing_url".into(), json!(billing_url));
    modes.insert_into(&mut data);
    data.insert("cli_version".into(), json!(current_version()));
    Value::Object(data)
}

/// The JSON without a usable key. `extra` is the one key that tells the
/// cases apart: `tier: keyless` when no key is set (search and fetch use the
/// keyless endpoints), `key_saved_for` (the bases that have a saved key)
/// when keys are saved only for other API bases.
fn unauthenticated_json(base: &str, extra: (&str, Value), hint: &str, modes: &Modes) -> Value {
    let mut data = serde_json::Map::new();
    data.insert("authenticated".into(), json!(false));
    data.insert("key_source".into(), Value::Null);
    data.insert("api_url".into(), json!(base));
    data.insert(extra.0.into(), extra.1);
    modes.insert_into(&mut data);
    data.insert("cli_version".into(), json!(current_version()));
    data.insert("hint".into(), json!(hint));
    Value::Object(data)
}

/// Report a missing usable key: the JSON on stdout, or for people the
/// `warning` (stderr), the API and mode lines (stdout) and `hint_shown`.
fn not_logged_in(output: Output, data: &Value, modes: &Modes, warning: &str, hint_shown: &str) {
    if output.is_machine() {
        print_machine(data, output);
        return;
    }
    ui::warning(warning);
    outln!("    API: {}", data["api_url"].as_str().unwrap_or_default());
    outln!("    {}", modes.line());
    ui::hint(hint_shown);
    eprintln!();
}

/// The fix when keys are saved only for other API bases.
pub(crate) fn other_base_hint(base: &str) -> String {
    format!(
        "Pass a key for {base} with KEENABLE_API_KEY or --api-key, or run `keenable login` to save one for it. To use a saved key, set {API_URL_ENV} to its address (unset, it is {DEFAULT_API_BASE_URL})."
    )
}

/// "Logged in to <org> as <email>", with what the API knows of each.
pub(crate) fn logged_in_line(user: &Value) -> String {
    let who = text(&user["email"])
        .or_else(|| text(&user["display_name"]))
        .or_else(|| text(&user["user_id"]));
    let org = text(&user["org_name"]).or_else(|| text(&user["org_id"]));
    let line = match (org, who) {
        (Some(org), Some(who)) => format!("Logged in to {org} as {who}"),
        (Some(org), None) => format!("Logged in to {org}"),
        (None, Some(who)) => format!("Logged in as {who}"),
        (None, None) => "Logged in".to_string(),
    };
    ui::one_line(&line)
}

fn login_hint_shown() -> String {
    format!("Next: {}", "keenable login".cyan())
}

/// Run `keenable status`.
pub async fn status(output: Output, api_key: Option<&str>) {
    let override_key = key_override_or_exit(api_key, output);
    let base = api::api_base();
    let (resolved, cfg) = match resolve_key(api_key.is_some(), override_key, base) {
        Ok(found) => found,
        Err(e) => handle_api_error((*e, false), output),
    };
    let modes = Modes::of(&cfg);

    if output.is_human() {
        ui::header("keenable status");
    }

    let (key, source) = match resolved {
        Resolved::Key { key, source } => (key, source),
        Resolved::Keyless => {
            let data = unauthenticated_json(base, ("tier", json!("keyless")), LOGIN_HINT, &modes);
            not_logged_in(
                output,
                &data,
                &modes,
                "Not logged in — search and fetch use the free tier",
                &login_hint_shown(),
            );
            return;
        }
        Resolved::OtherBase { saved_for } => {
            let hint = other_base_hint(base);
            let data =
                unauthenticated_json(base, ("key_saved_for", json!(saved_for)), &hint, &modes);
            not_logged_in(
                output,
                &data,
                &modes,
                &ui::printable(&format!(
                    "Not logged in to {base}: API keys are saved for {} only, and are not sent here",
                    saved_for.join(", ")
                )),
                &ui::printable(&hint),
            );
            return;
        }
    };

    // One client for both calls, so they can share its connections.
    let client = match api::api_key_client(&key) {
        Ok(client) => client,
        Err(e) => handle_api_error((e.into(), true), output),
    };
    let (user, billing) = tokio::join!(
        fetch_user(&client, base, &key),
        api::get_json_at(&client, base, "/v1/billing", TIMEOUT),
    );
    let user = user.unwrap_or_else(|e| handle_api_error((*e, true), output));
    // Server text can echo the key, in an error or an answer: it is masked
    // before any of it is shown.
    let scrubber = Scrubber::new(&key);
    let (balance, billing_url, balance_problem) = match billing {
        Ok(mut b) => {
            scrubber.value(&mut b);
            let balance = balance_of(&b);
            let problem = balance.is_none().then(|| ApiError {
                error: "the billing answer carried no balance".into(),
                ..Default::default()
            });
            let url = text(&b["account"]["billing_url"]).map(str::to_string);
            (balance, url, problem)
        }
        Err(e) => (None, None, Some(redact(*e, &key))),
    };

    if output.is_machine() {
        if let Some(err) = &balance_problem {
            // One line; -v adds the cause chain to it.
            let cause = err
                .cause()
                .filter(|_| crate::net::verbose())
                .map(|c| format!(" (cause: {c})"))
                .unwrap_or_default();
            ui::warning_line(&format!(
                "could not read the balance: {}{cause}",
                err.display()
            ));
        }
        let data = authenticated_json(
            source,
            &key,
            base,
            &user,
            balance.as_ref(),
            billing_url.as_deref(),
            &modes,
        );
        print_machine(&data, output);
        return;
    }

    // The report on stdout (so `status > file` keeps it); warnings on stderr.
    outln!(
        "   {}  {}",
        "✓".green().bold(),
        logged_in_line(&user).green()
    );
    outln!("    Key: {} (from {})", mask_key(&key), source.shown());
    match &balance {
        Some(balance) => outln!(
            "    Balance: {} ({})",
            money_shown(balance),
            billing_url
                .as_deref()
                .map_or_else(|| api::CONSOLE_URL.to_string(), ui::one_line)
        ),
        None => {
            if let Some(err) = &balance_problem {
                ui::warning(&format!("Balance unavailable: {}", err.display()));
                // The cause, or with -v the full chain.
                err.print_cause();
            }
        }
    }
    outln!("    API: {base}");
    outln!("    {}", modes.line());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_keeps_only_the_prefix_and_the_last_four() {
        assert_eq!(mask_key("keen_abcdefghijklmnopwxyz"), "keen_…wxyz");
        assert_eq!(mask_key("  keen_abcdefghijklmnopwxyz\n"), "keen_…wxyz");
        assert_eq!(mask_key("sk_live_abcdefghijkl1234"), "…1234");
        // Too short to hide most of it: nothing of its own is shown.
        assert_eq!(mask_key("keen_short"), "keen_…");
        assert_eq!(mask_key("abc"), "…");
        assert_eq!(mask_key(""), "…");
        // Never the whole key, whatever its length.
        for len in 0..40 {
            let key = format!("keen_{}", "x".repeat(len));
            let masked = mask_key(&key);
            assert!(masked.matches('x').count() <= 4, "{masked} for {key}");
        }
    }

    #[test]
    fn mask_counts_characters_not_bytes() {
        assert_eq!(mask_key("keen_ééééééééééééwxyé"), "keen_…wxyé");
    }

    #[test]
    fn key_source_follows_search_and_fetch() {
        let stored = || StoredKey::Usable("keen_stored".into());
        let none = Vec::new;
        assert_eq!(
            resolve(true, Some("keen_flag".into()), stored(), none()),
            Resolved::Key {
                key: "keen_flag".into(),
                source: KeySource::Flag
            }
        );
        assert_eq!(
            resolve(false, Some("keen_env".into()), stored(), none()),
            Resolved::Key {
                key: "keen_env".into(),
                source: KeySource::Env
            }
        );
        assert_eq!(
            resolve(false, None, stored(), vec!["https://x".into()]),
            Resolved::Key {
                key: "keen_stored".into(),
                source: KeySource::Config
            }
        );
        assert_eq!(
            resolve(false, None, StoredKey::None, none()),
            Resolved::Keyless
        );
        // Keys saved for other bases, under any base (not just production
        // seen from an override).
        let elsewhere = || vec!["https://staging.example".to_string()];
        assert_eq!(
            resolve(false, None, StoredKey::None, elsewhere()),
            Resolved::OtherBase {
                saved_for: elsewhere()
            }
        );
        assert_eq!(
            resolve(
                false,
                None,
                StoredKey::OtherBase {
                    saved_for: "https://api.keenable.ai".into()
                },
                vec!["https://api.keenable.ai".into()]
            ),
            Resolved::OtherBase {
                saved_for: vec!["https://api.keenable.ai".into()]
            }
        );
        // An override is used even when only another base's key is saved.
        assert!(matches!(
            resolve(
                false,
                Some("keen_env".into()),
                StoredKey::OtherBase {
                    saved_for: "x".into()
                },
                elsewhere()
            ),
            Resolved::Key {
                source: KeySource::Env,
                ..
            }
        ));
        assert_eq!(KeySource::Flag.as_str(), "flag");
        assert_eq!(KeySource::Env.as_str(), "env");
        assert_eq!(KeySource::Config.as_str(), "config");
    }

    fn user() -> Value {
        json!({
            "user_id": "usr_1",
            "email": "dev@example.com",
            "display_name": "Ada Lovelace",
            "org_id": "org_1",
            "org_name": "Example Inc"
        })
    }

    fn billing() -> Value {
        json!({
            "object": "billing",
            "prices": [],
            "account": {
                "balance": {"available": {"amount": 12.34, "amount_decimal": "12.34", "currency": "usd"}},
                "billing_url": "https://keenable.ai/console/billing",
                "as_of": "2026-11-28T12:00:00Z"
            }
        })
    }

    #[test]
    fn authenticated_json_has_the_documented_shape() {
        let data = authenticated_json(
            KeySource::Config,
            "keen_abcdefghijklmnopwxyz",
            "https://api.keenable.ai",
            &user(),
            balance_of(&billing()).as_ref(),
            text(&billing()["account"]["billing_url"]),
            &Modes {
                default: Some("pro".into()),
                forced: None,
            },
        );
        assert_eq!(
            data,
            json!({
                "authenticated": true,
                "key_source": "config",
                "key": "keen_…wxyz",
                "api_url": "https://api.keenable.ai",
                "user": {"email": "dev@example.com", "display_name": "Ada Lovelace"},
                "org": {"id": "org_1", "name": "Example Inc"},
                "balance": {"available": "12.34", "currency": "usd"},
                "billing_url": "https://keenable.ai/console/billing",
                "default_search_mode": "pro",
                "forced_search_mode": null,
                "cli_version": current_version(),
            })
        );
        let keys: Vec<&String> = data.as_object().unwrap().keys().collect();
        assert_eq!(keys[..3], ["authenticated", "key_source", "key"]);
        // The user id is not part of the output, and the key never is.
        let text = data.to_string();
        assert!(!text.contains("usr_1") && !text.contains("abcdefghijklmnop"));
    }

    #[test]
    fn missing_billing_gives_null_balance_and_billing_url() {
        let no_modes = Modes {
            default: None,
            forced: None,
        };
        let data = authenticated_json(
            KeySource::Env,
            "keen_x",
            "b",
            &user(),
            None,
            None,
            &no_modes,
        );
        assert_eq!(data["balance"], Value::Null);
        assert_eq!(data["billing_url"], Value::Null);
        assert_eq!(data["default_search_mode"], Value::Null);
        // Null identity fields stay null rather than disappear.
        let data = authenticated_json(
            KeySource::Env,
            "keen_x",
            "b",
            &json!({"user_id": "u", "email": null, "display_name": null, "org_id": "o", "org_name": null}),
            None,
            None,
            &no_modes,
        );
        assert_eq!(data["user"], json!({"email": null, "display_name": null}));
        assert_eq!(data["org"], json!({"id": "o", "name": null}));
    }

    #[test]
    fn balance_is_the_exact_decimal_string() {
        let b = json!({"account": {"balance": {"available": {"amount": 0.1, "amount_decimal": "0.100000001", "currency": "usd"}}}});
        assert_eq!(
            balance_of(&b),
            Some(json!({"available": "0.100000001", "currency": "usd"}))
        );
        // Falls back to the number when the decimal string is missing.
        let b = json!({"account": {"balance": {"available": {"amount": 5, "currency": "usd"}}}});
        assert_eq!(balance_of(&b).unwrap()["available"], "5");
        // Keyless shape (account null) and garbage have no balance.
        assert_eq!(balance_of(&json!({"account": null})), None);
        assert_eq!(balance_of(&json!("nope")), None);
    }

    #[test]
    fn money_reads_as_dollars() {
        let shown = |d: &str, c: &str| money_shown(&json!({"available": d, "currency": c}));
        assert_eq!(shown("12.34", "usd"), "$12.34");
        assert_eq!(shown("12.345678", "usd"), "$12.35");
        assert_eq!(shown("5", "usd"), "$5.00");
        assert_eq!(shown("0", "usd"), "$0.00");
        assert_eq!(shown("0.004", "usd"), "$0.004");
        assert_eq!(shown("-1.5", "usd"), "-$1.50");
        assert_eq!(shown("10", "eur"), "10 EUR");
    }

    #[test]
    fn keyless_and_other_base_json() {
        assert_eq!(
            unauthenticated_json(
                "https://api.keenable.ai",
                ("tier", json!("keyless")),
                LOGIN_HINT,
                &Modes {
                    default: None,
                    forced: None
                }
            ),
            json!({
                "authenticated": false,
                "key_source": null,
                "api_url": "https://api.keenable.ai",
                "tier": "keyless",
                "default_search_mode": null,
                "forced_search_mode": null,
                "cli_version": current_version(),
                "hint": LOGIN_HINT,
            })
        );
        let data = unauthenticated_json(
            "http://127.0.0.1:9",
            ("key_saved_for", json!(["https://api.keenable.ai"])),
            "hint",
            &Modes {
                default: Some("realtime".into()),
                forced: None,
            },
        );
        assert_eq!(data["authenticated"], false);
        assert_eq!(data["key_source"], Value::Null);
        assert_eq!(data["key_saved_for"], json!(["https://api.keenable.ai"]));
        assert_eq!(data["hint"], "hint");
        assert!(data.get("tier").is_none());
        let keys: Vec<&String> = data.as_object().unwrap().keys().collect();
        assert_eq!(keys[3], "key_saved_for");
    }

    #[test]
    fn logged_in_line_uses_what_the_api_knows() {
        assert_eq!(
            logged_in_line(&user()),
            "Logged in to Example Inc as dev@example.com"
        );
        assert_eq!(
            logged_in_line(
                &json!({"user_id": "u", "email": null, "display_name": "Ada", "org_id": "org_1", "org_name": null})
            ),
            "Logged in to org_1 as Ada"
        );
        assert_eq!(logged_in_line(&json!({})), "Logged in");
        // Server text can't drive the terminal.
        assert_eq!(
            logged_in_line(&json!({"email": "a@b.c\n\x1b[2J", "org_name": "X"})),
            "Logged in to X as a@b.c [2J"
        );
    }

    #[test]
    fn modes_take_only_valid_values() {
        let modes =
            Modes::of(&json!({"default_search_mode": "pro", "forced_search_mode": "turbo"}));
        assert_eq!(modes.default.as_deref(), Some("pro"));
        assert_eq!(modes.forced, None);
        let modes = Modes::of(&json!({"default_search_mode": "standard"}));
        assert_eq!(modes.default.as_deref(), Some("standard"));
        let modes = Modes::of(&json!({}));
        assert_eq!((modes.default, modes.forced), (None, None));
    }

    #[test]
    fn mode_line_says_what_search_sends() {
        let line = |default: Option<&str>, forced: Option<&str>| {
            Modes {
                default: default.map(String::from),
                forced: forced.map(String::from),
            }
            .line()
        };
        // A forced mode wins over the default and over --mode.
        assert_eq!(
            line(Some("realtime"), Some("pro")),
            "Search mode: pro (forced in keenable config; --mode is ignored)"
        );
        assert_eq!(line(Some("realtime"), None), "Default mode: realtime");
        assert_eq!(
            line(None, None),
            "Default mode: not set (the server's default applies)"
        );
    }

    #[test]
    fn redact_masks_the_key_in_every_text_field() {
        let key = "keen_abcdefghijklmnopwxyz";
        let err = ApiError {
            error: format!("bad key {key}"),
            message: Some(format!("key={key};")),
            fix: Some(format!("drop {key}")),
            transport_hint: Some(key.into()),
            chain: vec![format!("{key} → x")],
            ..Default::default()
        };
        let err = redact(err, key);
        for text in [
            err.error.as_str(),
            err.message.as_deref().unwrap(),
            err.fix.as_deref().unwrap(),
            err.transport_hint.as_deref().unwrap(),
            err.chain[0].as_str(),
        ] {
            assert!(!text.contains(key), "{text}");
            assert!(text.contains("keen_…wxyz"), "{text}");
        }
        // Nothing to do without the key in it, or with a blank key.
        assert_eq!(redact(ApiError::default(), " ").error, "");
    }

    #[test]
    fn scrubber_masks_the_key_in_answers_too() {
        let key = "keen_abcdefghijklmnopwxyz";
        let mut v = json!({
            "billing_url": format!("https://x/billing?key={key}"),
            "nested": [format!("{key}!"), 1, null],
            key: "as a key"
        });
        Scrubber::new(key).value(&mut v);
        let text = v.to_string();
        assert!(!text.contains(key), "{text}");
        assert_eq!(v["billing_url"], "https://x/billing?key=keen_…wxyz");
        assert_eq!(v["keen_…wxyz"], "as a key");
        // A blank key leaves everything as it is.
        let mut v = json!({"a": "b"});
        Scrubber::new(" ").value(&mut v);
        assert_eq!(v, json!({"a": "b"}));
    }

    #[test]
    fn an_answer_without_an_org_is_not_a_confirmed_key() {
        let err = unconfirmed_key();
        assert_eq!(err.exit_code(), crate::api::exit_code::ERROR);
        assert!(err.hint(true).unwrap().contains("KEENABLE_API_URL"));
    }
}
