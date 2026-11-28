//! `keenable status`: who the CLI calls the API as, at a glance (like
//! `gh auth status`). Reports where the key comes from, the key's user and
//! organization (`GET /v1/auth/user`) and the organization's balance
//! (`GET /v1/billing`). Both calls go direct, never through the daemon, and
//! only with a key: a key saved for another API base is reported, never sent.

use std::time::Duration;

use colored::Colorize;
use serde_json::{Value, json};

use crate::api::{self, ApiError, LOGIN_HINT};
use crate::commands::search::{
    handle_api_error, is_search_mode, key_override_or_exit, stored_key_not_used_hint,
};
use crate::config::{self, StoredKey};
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
    pub(crate) fn as_str(self) -> &'static str {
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
    /// Only another API base's key is saved: never sent here.
    OtherBase {
        saved_for: String,
    },
    Keyless,
}

/// `override_key` is the `--api-key` / `KEENABLE_API_KEY` key (blank ones
/// already handled), `flag_given` whether `--api-key` was passed (the flag
/// wins over the env var), `stored` the saved key as seen from this base.
pub(crate) fn resolve(
    flag_given: bool,
    override_key: Option<String>,
    stored: StoredKey,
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
        StoredKey::OtherBase { saved_for } => Resolved::OtherBase { saved_for },
        StoredKey::None => Resolved::Keyless,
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

/// `default_search_mode` from the config, when it is a mode search accepts
/// (`standard` is the legacy name of `realtime`).
fn default_mode_of(cfg: &Value) -> Option<String> {
    cfg["default_search_mode"]
        .as_str()
        .filter(|m| is_search_mode(m))
        .map(str::to_string)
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
    default_search_mode: Option<&str>,
) -> Value {
    json!({
        "authenticated": true,
        "key_source": source.as_str(),
        "key": mask_key(key),
        "api_url": base,
        "user": {
            "email": user["email"],
            "display_name": user["display_name"],
        },
        "org": {
            "id": user["org_id"],
            "name": user["org_name"],
        },
        "balance": balance,
        "billing_url": billing_url,
        "default_search_mode": default_search_mode,
        "cli_version": current_version(),
    })
}

/// The JSON without a usable key. `extra` is the one key that tells the
/// cases apart: `tier: keyless` when no key is set (search and fetch use the
/// keyless endpoints), `key_saved_for` when the only saved key belongs to
/// another API base (search and fetch stop then, so there is no `tier`).
fn unauthenticated_json(
    base: &str,
    extra: (&str, Value),
    hint: &str,
    default_search_mode: Option<&str>,
) -> Value {
    let mut data = serde_json::Map::new();
    data.insert("authenticated".into(), json!(false));
    data.insert("key_source".into(), Value::Null);
    data.insert("api_url".into(), json!(base));
    data.insert(extra.0.into(), extra.1);
    data.insert("default_search_mode".into(), json!(default_search_mode));
    data.insert("cli_version".into(), json!(current_version()));
    data.insert("hint".into(), json!(hint));
    Value::Object(data)
}

/// Report a missing usable key: the JSON on stdout, or for people the
/// `warning`, the API and mode lines and `hint_shown`.
fn not_logged_in(output: Output, data: &Value, warning: &str, hint_shown: &str) {
    if output.is_machine() {
        print_machine(data, output);
        return;
    }
    ui::warning(warning);
    ui::info(&format!(
        "API: {}",
        data["api_url"].as_str().unwrap_or_default()
    ));
    ui::info(&mode_line(data["default_search_mode"].as_str()));
    ui::hint(hint_shown);
    eprintln!();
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

fn mode_line(mode: Option<&str>) -> String {
    format!(
        "Default mode: {}",
        mode.unwrap_or("not set (the server's default applies)")
    )
}

fn login_hint_shown() -> String {
    format!("Next: {}", "keenable login".cyan())
}

/// Run `keenable status`.
pub async fn status(output: Output, api_key: Option<&str>) {
    let override_key = key_override_or_exit(api_key, output);
    let has_home = config::home_dir().is_some();
    if override_key.is_none() && !has_home {
        handle_api_error((ApiError::no_home(), false), output);
    }
    // Without a home directory there is no config to read (and reading it
    // would exit): only reached with a key override.
    let cfg = if has_home {
        config::get_config()
    } else {
        Value::Null
    };
    let stored = if override_key.is_some() {
        StoredKey::None
    } else {
        config::stored_key_in(&cfg)
    };
    let base = api::api_base();
    let mode = default_mode_of(&cfg);

    if output.is_human() {
        ui::header("keenable status");
    }

    let (key, source) = match resolve(api_key.is_some(), override_key, stored) {
        Resolved::Key { key, source } => (key, source),
        Resolved::Keyless => {
            let data = unauthenticated_json(
                base,
                ("tier", json!("keyless")),
                LOGIN_HINT,
                mode.as_deref(),
            );
            not_logged_in(
                output,
                &data,
                "Not logged in — search and fetch use the free tier",
                &login_hint_shown(),
            );
            return;
        }
        Resolved::OtherBase { saved_for } => {
            let hint = stored_key_not_used_hint(&saved_for);
            let data = unauthenticated_json(
                base,
                ("key_saved_for", json!(saved_for)),
                &hint,
                mode.as_deref(),
            );
            not_logged_in(
                output,
                &data,
                &format!(
                    "Not logged in to {base}: the stored API key was saved for {saved_for} and is not sent here"
                ),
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
        api::get_json_at(&client, base, "/v1/auth/user", TIMEOUT),
        api::get_json_at(&client, base, "/v1/billing", TIMEOUT),
    );
    let user = match user {
        Ok(user) => user,
        Err(e) => handle_api_error((*e, true), output),
    };
    let (balance, billing_url, balance_problem) = match &billing {
        Ok(b) => {
            let balance = balance_of(b);
            let problem = balance
                .is_none()
                .then(|| "the billing answer carried no balance".to_string());
            (balance, text(&b["account"]["billing_url"]), problem)
        }
        Err(e) => (None, None, Some(e.display())),
    };

    if output.is_machine() {
        if let Some(why) = &balance_problem {
            ui::warning_line(&format!("could not read the balance: {why}"));
        }
        let data = authenticated_json(
            source,
            &key,
            base,
            &user,
            balance.as_ref(),
            billing_url,
            mode.as_deref(),
        );
        print_machine(&data, output);
        return;
    }

    ui::success(&logged_in_line(&user));
    ui::info(&format!(
        "Key: {} (from {})",
        mask_key(&key),
        source.shown()
    ));
    match &balance {
        Some(balance) => ui::info(&format!(
            "Balance: {} ({})",
            money_shown(balance),
            billing_url.map_or_else(|| api::CONSOLE_URL.to_string(), ui::one_line)
        )),
        None => ui::warning(&format!(
            "Balance unavailable: {}",
            balance_problem.as_deref().unwrap_or_default()
        )),
    }
    ui::info(&format!("API: {base}"));
    ui::info(&mode_line(mode.as_deref()));
    eprintln!();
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
        assert_eq!(
            resolve(true, Some("keen_flag".into()), stored()),
            Resolved::Key {
                key: "keen_flag".into(),
                source: KeySource::Flag
            }
        );
        assert_eq!(
            resolve(false, Some("keen_env".into()), stored()),
            Resolved::Key {
                key: "keen_env".into(),
                source: KeySource::Env
            }
        );
        assert_eq!(
            resolve(false, None, stored()),
            Resolved::Key {
                key: "keen_stored".into(),
                source: KeySource::Config
            }
        );
        assert_eq!(resolve(false, None, StoredKey::None), Resolved::Keyless);
        assert_eq!(
            resolve(
                false,
                None,
                StoredKey::OtherBase {
                    saved_for: "https://api.keenable.ai".into()
                }
            ),
            Resolved::OtherBase {
                saved_for: "https://api.keenable.ai".into()
            }
        );
        // An override is used even when only another base's key is saved.
        assert!(matches!(
            resolve(
                false,
                Some("keen_env".into()),
                StoredKey::OtherBase {
                    saved_for: "x".into()
                }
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
            Some("pro"),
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
        let data = authenticated_json(KeySource::Env, "keen_x", "b", &user(), None, None, None);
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
            None,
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
                None
            ),
            json!({
                "authenticated": false,
                "key_source": null,
                "api_url": "https://api.keenable.ai",
                "tier": "keyless",
                "default_search_mode": null,
                "cli_version": current_version(),
                "hint": LOGIN_HINT,
            })
        );
        let data = unauthenticated_json(
            "http://127.0.0.1:9",
            ("key_saved_for", json!("https://api.keenable.ai")),
            "hint",
            Some("realtime"),
        );
        assert_eq!(data["authenticated"], false);
        assert_eq!(data["key_source"], Value::Null);
        assert_eq!(data["key_saved_for"], "https://api.keenable.ai");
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
    fn default_mode_takes_only_valid_modes() {
        assert_eq!(
            default_mode_of(&json!({"default_search_mode": "pro"})),
            Some("pro".into())
        );
        assert_eq!(
            default_mode_of(&json!({"default_search_mode": "standard"})),
            Some("standard".into())
        );
        assert_eq!(
            default_mode_of(&json!({"default_search_mode": "turbo"})),
            None
        );
        assert_eq!(default_mode_of(&json!({})), None);
    }
}
