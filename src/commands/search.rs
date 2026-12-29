use colored::Colorize;
use serde_json::{Value, json};

use crate::api::{ApiError, CAUSE_SEPARATOR, api_key_client, bare_client, handle_response};
use crate::config;
use crate::constants::{LEGACY_STANDARD_MODE, SEARCH_MODES};
use crate::daemon::{self, DaemonRequest};
use crate::filter::Shape;
use crate::net;
use crate::output::{Output, print_machine, print_result};
use crate::ui;

pub struct SearchFilters {
    pub site: Option<String>,
    pub exclude_domains: Vec<String>,
    pub acquired_after: Option<String>,
    pub acquired_before: Option<String>,
    pub published_after: Option<String>,
    pub published_before: Option<String>,
    pub query_time: Option<String>,
}

impl SearchFilters {
    pub(crate) fn to_json(&self) -> Value {
        let mut map = serde_json::Map::new();
        if let Some(v) = &self.site {
            map.insert("site".into(), json!(v));
        }
        if !self.exclude_domains.is_empty() {
            map.insert("exclude_domains".into(), json!(self.exclude_domains));
        }
        if let Some(v) = &self.acquired_after {
            map.insert("acquired_after".into(), json!(v));
        }
        if let Some(v) = &self.acquired_before {
            map.insert("acquired_before".into(), json!(v));
        }
        if let Some(v) = &self.published_after {
            map.insert("published_after".into(), json!(v));
        }
        if let Some(v) = &self.published_before {
            map.insert("published_before".into(), json!(v));
        }
        if let Some(v) = &self.query_time {
            map.insert("query_time".into(), json!(v));
        }
        Value::Object(map)
    }
}

/// Trims each entry. Blank entries are kept so the server rejects them.
pub fn trim_domain_entries(raw: Vec<String>) -> Vec<String> {
    raw.iter().map(|v| v.trim().to_string()).collect()
}

fn response_warning(data: &Value) -> Option<&str> {
    data["warning"]
        .as_str()
        .map(str::trim)
        .filter(|w| !w.is_empty())
}

/// `--moderation`: drops results a safety model judges unsafe at this level.
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moderation {
    Moderate,
    Strict,
}

impl Moderation {
    pub fn as_str(self) -> &'static str {
        match self {
            Moderation::Moderate => "moderate",
            Moderation::Strict => "strict",
        }
    }
}

/// The `--moderation` value as given: a level, or empty (`--moderation ""`),
/// which counts as not given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModerationFlag(pub Option<Moderation>);

/// `--mode` values: the search modes, plus the legacy "standard" (sent as
/// "realtime"), which is accepted but not listed in `--help`.
pub fn mode_value_parser() -> clap::builder::PossibleValuesParser {
    use clap::builder::{PossibleValue, PossibleValuesParser};
    PossibleValuesParser::new(
        SEARCH_MODES
            .iter()
            .copied()
            .map(PossibleValue::new)
            .chain([PossibleValue::new(LEGACY_STANDARD_MODE).hide(true)]),
    )
}

/// Parses `--moderation`: `moderate` or `strict` (any case, surrounding
/// spaces ignored), or an empty value for no moderation.
pub fn parse_moderation_flag(value: &str) -> Result<ModerationFlag, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Ok(ModerationFlag(None));
    }
    <Moderation as clap::ValueEnum>::from_str(trimmed, true)
        .map(|level| ModerationFlag(Some(level)))
        .map_err(|_| "possible values: moderate, strict, or empty for no moderation".to_string())
}

/// Messages of the response's `warnings` (deprecated parameters the request
/// used), falling back to the code when a warning has no message.
fn response_warnings(data: &Value) -> Vec<String> {
    data["warnings"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|w| {
                    [&w["message"], &w["code"]]
                        .into_iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .find(|t| !t.is_empty())
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Non-filter search parameters; unset ones are left to the server default.
#[derive(Default)]
pub struct SearchOptions {
    pub snippet_max_length: Option<u64>,
    pub max_results: Option<u64>,
    /// Groups related calls (search and fetch) under one session.
    pub session_id: Option<String>,
    /// What the search is for. The API ranks results by the query and the objective together; it logs the objective except for zero-data-retention organizations.
    pub objective: Option<String>,
    /// Sent only when given; omitted means no moderation.
    pub moderation: Option<Moderation>,
    /// The model making the call (`--client-model`), sent as a header.
    pub client_model: Option<String>,
}

impl SearchOptions {
    pub(crate) fn to_json(&self) -> Value {
        let mut map = serde_json::Map::new();
        if let Some(n) = self.snippet_max_length {
            map.insert("snippet_max_length".into(), json!(n));
        }
        if let Some(n) = self.max_results {
            map.insert("max_results".into(), json!(n));
        }
        if let Some(id) = &self.session_id {
            map.insert("session_id".into(), json!(id));
        }
        if let Some(objective) = self
            .objective
            .as_deref()
            .map(str::trim)
            .filter(|o| !o.is_empty())
        {
            map.insert("objective".into(), json!(objective));
        }
        if let Some(level) = self.moderation {
            map.insert("moderation".into(), json!(level.as_str()));
        }
        Value::Object(map)
    }
}

/// Resolve the API key. Returns Some(key) for authenticated requests, None for public endpoints.
/// Trimmed — stray whitespace breaks HTTP header building.
fn resolve_api_key(override_key: Option<&str>) -> Option<String> {
    if let Some(key) = override_key {
        return Some(key.trim().to_string());
    }
    config::get_api_key()
}

/// What the --api-key flag and the KEENABLE_API_KEY env var ask for.
#[derive(Debug, PartialEq)]
enum KeyOverride {
    /// Use this key; bypasses the daemon (whose cached auth state may differ).
    Key(String),
    /// Neither is set: the stored key, or the public endpoints.
    Unset,
    /// KEENABLE_API_KEY is set but blank: ignored, with a warning.
    BlankEnv,
    /// --api-key was passed a blank value: an error, never a silent fallback
    /// to another key or to anonymous requests.
    BlankFlag,
}

/// Effective key override: --api-key flag, then the KEENABLE_API_KEY env var.
fn key_override(flag: Option<&str>, env: Option<&str>) -> KeyOverride {
    let key = |s: &str| Some(s.trim()).filter(|s| !s.is_empty()).map(str::to_string);
    match (flag, env) {
        (Some(flag), _) => key(flag).map_or(KeyOverride::BlankFlag, KeyOverride::Key),
        (None, Some(env)) => key(env).map_or(KeyOverride::BlankEnv, KeyOverride::Key),
        (None, None) => KeyOverride::Unset,
    }
}

const BLANK_ENV_KEY_WARNING: &str = "KEENABLE_API_KEY is set but empty; ignoring it.";

/// The key override for this command. A blank --api-key exits 1 in the
/// command's own output format; a blank KEENABLE_API_KEY warns on stderr.
pub(crate) fn key_override_or_exit(flag: Option<&str>, output: Output) -> Option<String> {
    key_override_checked(flag, output).unwrap_or_else(|e| handle_api_error((*e, false), output))
}

/// `key_override_or_exit` without the exit: a blank --api-key is the error.
pub(crate) fn key_override_checked(
    flag: Option<&str>,
    output: Output,
) -> Result<Option<String>, Box<ApiError>> {
    let env = std::env::var("KEENABLE_API_KEY").ok();
    match key_override(flag, env.as_deref()) {
        KeyOverride::Key(key) => Ok(Some(key)),
        KeyOverride::Unset => Ok(None),
        KeyOverride::BlankEnv => {
            // YAML / JSON: the one-line `warning: …` scripts read on stderr.
            if output.is_machine() {
                ui::warning_line(BLANK_ENV_KEY_WARNING);
            } else {
                ui::warning(BLANK_ENV_KEY_WARNING);
            }
            Ok(None)
        }
        KeyOverride::BlankFlag => Err(Box::new(blank_flag_key())),
    }
}

fn blank_flag_key() -> ApiError {
    ApiError {
        error: "Empty API key".into(),
        message: Some("--api-key was given an empty value.".into()),
        transport_hint: Some(
            "Remove --api-key, then set KEENABLE_API_KEY for a one-off key or use the stored key."
                .into(),
        ),
        ..Default::default()
    }
}

/// Older servers still return `description`; fold it into `snippet` when no
/// snippet exists and drop the field — the CLI never outputs `description`.
fn fold_description_into_snippet(data: &mut Value) {
    let Some(results) = data["results"].as_array_mut() else {
        return;
    };
    for result in results {
        let Some(obj) = result.as_object_mut() else {
            continue;
        };
        let Some(desc) = obj.remove("description") else {
            continue;
        };
        let has_snippet = obj
            .get("snippet")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty());
        if !has_snippet && desc.as_str().is_some_and(|d| !d.is_empty()) {
            obj.insert("snippet".into(), desc);
        }
    }
}

/// Values below this (1973-03-03 in seconds) are not treated as epochs:
/// short digit runs like `2026` or `20261022` are more likely a year or a
/// compact date than a 1970 timestamp, so they are left as sent.
const EPOCH_MIN: f64 = 1e8;

/// Epoch values at or above this are milliseconds: 1e11 seconds is the year
/// 5138, while 1e11 milliseconds is 1973. Same thresholds as the SDKs.
const EPOCH_MS_THRESHOLD: f64 = 1e11;

/// Seconds since the Unix epoch as RFC 3339 UTC (`2026-10-22T19:00:00Z`).
/// None outside years 1970..=9999, which no real page date falls in.
fn epoch_to_rfc3339(secs: i64) -> Option<String> {
    // 253402300800 = 10000-01-01T00:00:00Z
    if !(0..253_402_300_800).contains(&secs) {
        return None;
    }
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Civil-from-days (Howard Hinnant's algorithm), proleptic Gregorian.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    Some(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        year,
        month,
        day,
        rem / 3_600,
        rem % 3_600 / 60,
        rem % 60
    ))
}

/// Fetch returns dates as a Unix epoch number while search returns ISO
/// strings. Normalize a numeric (or all-digit string) epoch to RFC 3339 UTC,
/// treating values >= 1e11 as milliseconds. None leaves the value as-is:
/// ISO strings, values below 1e8, and anything unparseable pass through
/// untouched.
fn epoch_value_to_rfc3339(value: &Value) -> Option<String> {
    let raw = match value {
        Value::Number(n) => n.as_f64()?,
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() || !t.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            t.parse::<f64>().ok()?
        }
        _ => return None,
    };
    if !raw.is_finite() || raw < EPOCH_MIN {
        return None;
    }
    let secs = if raw >= EPOCH_MS_THRESHOLD {
        raw / 1_000.0
    } else {
        raw
    };
    epoch_to_rfc3339(secs.floor() as i64)
}

/// Rewrite fetch's epoch `published_at` / `acquired_at` as RFC 3339 so both
/// commands emit the same type for the same field.
fn normalize_fetch_dates(data: &mut Value) {
    let Some(obj) = data.as_object_mut() else {
        return;
    };
    for key in ["published_at", "acquired_at"] {
        if let Some(iso) = obj.get(key).and_then(epoch_value_to_rfc3339) {
            obj.insert(key.into(), Value::String(iso));
        }
    }
}

/// The note the fetch API appends to content cut at `max_chars`:
/// `..._This content has been truncated to stay below N characters_...`
const TRUNCATION_NOTE_PREFIX: &str = "..._This content has been truncated to stay below ";
const TRUNCATION_NOTE_SUFFIX: &str = " characters_...";

/// Whether fetched content ends with the API's exact truncation sentence
/// (N is one or more digits), optionally followed by whitespace.
/// Best-effort: it reads false if the API's wording changes.
fn is_truncated(content: &str) -> bool {
    let Some(rest) = content.trim_end().strip_suffix(TRUNCATION_NOTE_SUFFIX) else {
        return false;
    };
    let digits = rest.len() - rest.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    digits > 0 && rest[..rest.len() - digits].ends_with(TRUNCATION_NOTE_PREFIX)
}

/// Flag truncated fetch content with `truncated: true`, placed just before
/// `content` so agents see it before the (long) text. Content stays verbatim.
fn mark_truncated(data: &mut Value) {
    let Some(obj) = data.as_object_mut() else {
        return;
    };
    if !obj
        .get("content")
        .and_then(Value::as_str)
        .is_some_and(is_truncated)
    {
        return;
    }
    let mut out = serde_json::Map::with_capacity(obj.len() + 1);
    for (k, v) in std::mem::take(obj) {
        if k == "content" {
            out.insert("truncated".into(), Value::Bool(true));
        }
        if k != "truncated" {
            out.insert(k, v);
        }
    }
    *obj = out;
}

/// "published: …  acquired: …" for pretty output, or None when neither is set.
/// Bare digit strings (an epoch too small to convert) are not dates to show.
fn dates_line(item: &Value) -> Option<String> {
    let mut dates = Vec::new();
    for (key, label) in [("published_at", "published"), ("acquired_at", "acquired")] {
        if let Some(v) = item[key]
            .as_str()
            .filter(|v| !v.trim().bytes().all(|b| b.is_ascii_digit()))
        {
            dates.push(format!("{}: {}", label, v));
        }
    }
    (!dates.is_empty()).then(|| dates.join("  "))
}

/// A failed daemon round-trip that a direct request should retry: the
/// daemon's network state (OS trust store, system proxy) may be stale, so a
/// transport failure gets one fresh attempt. Timeouts are not retried — that
/// would double an already long wait. A response without structured data
/// comes from an older daemon or a malformed request; retry those too.
fn retry_directly(req: &DaemonRequest, resp: &daemon::DaemonResponse) -> bool {
    match &resp.data {
        None => true,
        Some(d) => d["transport"] == true && d["timeout"] != true && !bills_every_page(req),
    }
}

/// A keyed POST /v1/fetch bills each of its up to 20 pages. A transport error
/// can come after the API read and billed them, so it is never resent.
/// The keyless POST is free and may be.
fn bills_every_page(req: &DaemonRequest) -> bool {
    req.command == "fetch" && req.body.is_some() && !req.keyless
}

/// A failed request, with whether it was sent with an API key. Captured at
/// send time so the hint matches the request even if a concurrent login or
/// logout changes the stored key before the error is shown. Boxed: it is
/// only built on the error path, and keeps `Result` small as ApiError grows.
type Failure = Box<(ApiError, bool)>;

/// Execute a request. When an API key override is provided, or with
/// --verbose (so the network details shown are this process's own), go
/// direct (skip daemon). Otherwise try daemon first, fall back to direct HTTP.
async fn execute(req: &DaemonRequest, api_key_override: Option<&str>) -> Result<Value, Failure> {
    if api_key_override.is_none() {
        // Without a key override the stored key (and the daemon) live under
        // the home directory; report a missing one in the command's own
        // output format. With a key override nothing there is needed.
        if config::home_dir().is_none() {
            let err = ApiError::no_home();
            return Err(Box::new((err, false)));
        }
        if let config::StoredKey::OtherBase { saved_for } = config::stored_key() {
            return Err(Box::new((stored_key_not_used(&saved_for), false)));
        }
    }
    let use_daemon = api_key_override.is_none() && !net::verbose();
    // A bad SSL_CERT_FILE must surface as a clear error, not as a daemon
    // that fails to start. Its hint doesn't depend on the auth state.
    net::check_cert_file().map_err(|e| Box::new((ApiError::from(e), false)))?;
    if use_daemon && daemon::ensure_daemon().is_ok() {
        match daemon::daemon_request(req).await {
            Ok(resp) if resp.ok => return Ok(resp.data.unwrap_or(Value::Null)),
            // Every command is a read, so a daemon failure is safe to retry
            // directly, whether it happened before or after the request may
            // have reached the API. The exception is a keyed fetch, which
            // bills every page: see `bills_every_page`. Stop this base's daemon so the
            // next command gets one with fresh network state.
            Ok(resp) if retry_directly(req, &resp) => daemon::kill_current_daemon(),
            Ok(resp)
                if bills_every_page(req)
                    && resp
                        .data
                        .as_ref()
                        .is_some_and(|d| d["transport"] == true && d["timeout"] != true) =>
            {
                daemon::kill_current_daemon();
                return Err(daemon_response_to_api_error(resp));
            }
            Ok(resp) => return Err(daemon_response_to_api_error(resp)),
            Err(_) => {} // Fall through to direct
        }
    }

    // Direct HTTP
    let api_key = resolve_api_key(api_key_override);
    let authenticated = api_key.is_some();
    let client = match &api_key {
        Some(key) => api_key_client(key),
        None => bare_client(),
    };
    let client = client.map_err(|e| Box::new((ApiError::from(e), authenticated)))?;
    send_direct(&client, req, authenticated)
        .await
        .map_err(|e| Box::new((*e, authenticated)))
}

/// The stored key belongs to another API base than the one this process
/// talks to. Stop rather than send it there, or quietly go anonymous.
pub(crate) fn stored_key_not_used(saved_for: &str) -> ApiError {
    let base = crate::api::api_base();
    ApiError {
        error: "Stored API key not used".into(),
        message: Some(format!(
            "The stored API key was saved for {saved_for} and is not sent to {base}."
        )),
        transport_hint: Some(stored_key_not_used_hint(saved_for)),
        ..Default::default()
    }
}

/// The fix when the only stored key was saved for `saved_for`, another
/// API base than the current one.
pub(crate) fn stored_key_not_used_hint(saved_for: &str) -> String {
    let base = crate::api::api_base();
    format!(
        "Pass a key for {base} with KEENABLE_API_KEY, or run `keenable login` with {} set to save one for it. Unset {} to use {saved_for}.",
        crate::constants::API_URL_ENV,
        crate::constants::API_URL_ENV
    )
}

async fn send_direct(
    client: &reqwest::Client,
    req: &DaemonRequest,
    authenticated: bool,
) -> Result<Value, Box<ApiError>> {
    let send_err = |e: reqwest::Error| Box::new(ApiError::from_transport(&e));
    let missing = |field: &str| {
        Box::new(ApiError {
            error: format!("Missing {}", field),
            ..Default::default()
        })
    };

    match req.command.as_str() {
        "search" => {
            let request = req
                .search_request(client, crate::api::api_base(), authenticated)
                .ok_or_else(|| missing("body"))?;
            handle_response(request.send().await.map_err(send_err)?).await
        }
        "fetch" => {
            let request = req
                .fetch_request(client, crate::api::api_base(), authenticated)
                .ok_or_else(|| missing("urls"))?;
            handle_response(request.send().await.map_err(send_err)?).await
        }
        _ => Err(Box::new(ApiError {
            error: format!("Unknown command: {}", req.command),
            ..Default::default()
        })),
    }
}

/// Reconstruct an ApiError from a failed DaemonResponse, with the auth state
/// the daemon sent it with. The daemon forwards the structured error value
/// (and `authenticated`) in `data`; a daemon from an older version omits
/// `authenticated`, so fall back to the stored key it would have loaded.
fn daemon_response_to_api_error(resp: daemon::DaemonResponse) -> Failure {
    let authenticated = resp
        .data
        .as_ref()
        .and_then(|d| d["authenticated"].as_bool())
        .unwrap_or_else(|| config::get_api_key().is_some());
    Box::new((daemon_error(resp), authenticated))
}

fn daemon_error(resp: daemon::DaemonResponse) -> ApiError {
    if let Some(data) = &resp.data {
        // Daemon forwards the structured error from handle_response
        let error = data["error"]
            .as_str()
            .unwrap_or("Request failed")
            .to_string();
        let message = data["message"].as_str().map(|s| s.to_string());
        let retry_after = data["retry_after"].as_u64();
        let status = data["status"].as_u64().unwrap_or(0) as u16;
        let request_id = data["request_id"].as_str().map(|s| s.to_string());
        let rate_limit_reset = data["rate_limit_reset"].as_str().map(|s| s.to_string());
        let text = |key: &str| data[key].as_str().map(str::to_string);
        let cause = text("cause");
        let mut chain: Vec<String> = Vec::new();
        if let Some(c) = &cause {
            chain.push(message.clone().unwrap_or_else(|| error.clone()));
            chain.extend(c.split(CAUSE_SEPARATOR).map(str::to_string));
        } else {
            chain.extend(message.iter().cloned());
        }
        return ApiError {
            status,
            error,
            message,
            retry_after,
            rate_limit_reset,
            request_id,
            // The daemon adds `hint` only for transport and setup failures.
            transport_hint: text("hint"),
            chain,
            transport: data["transport"] == true,
            timeout: data["timeout"] == true,
            ..Default::default()
        }
        .with_v1_fields(data);
    }
    // Fallback: use the plain error string
    ApiError {
        error: resp.error.unwrap_or("Unknown error".to_string()),
        ..Default::default()
    }
}

/// A Money value's `amount` as exact decimal text: a string `amount`
/// (backend #947 on), else `amount_decimal` (older servers, which send the
/// amount as a number next to it), else a whole-number `amount`, which JSON
/// decoding keeps exactly. A fractional numeric `amount` alone is not read:
/// it is decoded through f64, so its digits may no longer be the ones the
/// server sent. None for anything that isn't a plain decimal, so server text
/// never reaches the terminal unchecked.
fn money_amount(money: &Value) -> Option<String> {
    let text = match (&money["amount"], &money["amount_decimal"]) {
        (Value::String(s), _) | (_, Value::String(s)) => s.clone(),
        (Value::Number(n), _) if !n.is_f64() => n.to_string(),
        _ => return None,
    };
    let digits = text.strip_prefix('-').unwrap_or(&text);
    let (int, frac) = digits.split_once('.').unwrap_or((digits, "0"));
    let all_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    (all_digits(int) && all_digits(frac)).then_some(text)
}

/// Orders two plain decimals (as `money_amount` returns them) exactly.
fn cmp_decimal(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    // (negative, integer digits without leading zeros, fraction without
    // trailing zeros); zero is never negative.
    fn parts(s: &str) -> (bool, &str, &str) {
        let neg = s.starts_with('-');
        let s = s.trim_start_matches('-');
        let (int, frac) = s.split_once('.').unwrap_or((s, ""));
        let int = int.trim_start_matches('0');
        let frac = frac.trim_end_matches('0');
        (neg && !(int.is_empty() && frac.is_empty()), int, frac)
    }
    let magnitude = |(ai, af): (&str, &str), (bi, bf): (&str, &str)| {
        ai.len().cmp(&bi.len()).then(ai.cmp(bi)).then(af.cmp(bf))
    };
    let (an, ai, af) = parts(a);
    let (bn, bi, bf) = parts(b);
    match (an, bn) {
        (false, true) => Ordering::Greater,
        (true, false) => Ordering::Less,
        (false, false) => magnitude((ai, af), (bi, bf)),
        (true, true) => magnitude((bi, bf), (ai, af)),
    }
}

/// A balance as shown: `$399.996` in US dollars, `-$3.5` below zero, the
/// amount and currency code for any other currency.
fn format_money(amount: &str, currency: Option<&str>) -> String {
    match currency {
        Some(code) if !code.eq_ignore_ascii_case("usd") => {
            if code.bytes().all(|b| b.is_ascii_alphabetic()) {
                format!("{amount} {}", code.to_ascii_uppercase())
            } else {
                amount.to_string()
            }
        }
        _ => match amount.strip_prefix('-') {
            Some(abs) => format!("-${abs}"),
            None => format!("${amount}"),
        },
    }
}

/// Pretty-mode line with what the organization has left after this call.
/// Prefers `usage.balance` (dollars, printed exactly as sent) and falls back
/// to `usage.credits_remaining` from servers before backend #951. Keyless
/// requests carry no usage, so nothing is printed for them.
fn balance_line(data: &Value) -> Option<String> {
    let usage = &data["usage"];
    let (what, shown) = if let Some(amount) = money_amount(&usage["balance"]) {
        let currency = usage["balance"]["currency"].as_str();
        ("Balance", format_money(&amount, currency))
    } else {
        let left = usage["credits_remaining"].as_f64()?;
        let shown = if left.fract() == 0.0 {
            format!("{}", left as i64)
        } else {
            format!("{left:.2}")
        };
        ("Credits", shown)
    };
    Some(format!(
        "{what} left: {shown} ({})",
        crate::api::CONSOLE_URL
    ))
}

/// Pretty-mode footer line with the call's `id`, the id
/// `keenable feedback --search/--fetch` takes.
fn call_id_line(data: &Value) -> Option<String> {
    id_text(data).map(|id| format!("id: {id}"))
}

/// A response's or result's `id`, printable on one line; None when absent
/// or blank.
fn id_text(data: &Value) -> Option<String> {
    let id = data["id"].as_str().map(str::trim)?;
    (!id.is_empty()).then(|| ui::one_line(id))
}

/// Variables that pick the key, the API or the stored config. A one-shot
/// `VAR=… keenable …` can't be told from an exported one, so a printed
/// command could page another organization's list.
const ACCOUNT_ENV: [&str; 3] = [
    "KEENABLE_API_KEY",
    crate::constants::API_URL_ENV,
    "KEENABLE_HOME",
];

pub(crate) fn account_overridden(api_key_flag: bool) -> bool {
    api_key_flag
        || ACCOUNT_ENV
            .iter()
            .any(|var| std::env::var_os(var).is_some_and(|v| !v.is_empty()))
}

/// Fetch error codes caused by the page or by Keenable's fetching and
/// coverage, where `-p` suggests `keenable feedback --negative`: every
/// `target_error` of the catalog, plus `not_stored` (no indexed copy). The
/// caller's own input errors, rate limits, auth, billing and keyless
/// refusals, and Keenable's 5xx errors get none.
pub const FEEDBACK_NUDGE_ERRORS: &[&str] = &[
    "page_not_found",
    "target_unreachable",
    "target_timeout",
    "target_blocked",
    "target_rate_limited",
    "target_paywalled",
    "target_wrong_page",
    "content_not_extracted",
    "target_http_error",
    "not_stored",
];

/// The call's top-level `id` when it can be pasted into a command as is.
/// The API sends it only when feedback is on for the caller, so a missing
/// id means no nudge.
fn nudge_id(data: &Value) -> Option<&str> {
    data["id"].as_str().filter(|id| {
        !id.is_empty()
            && !id.starts_with('-')
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    })
}

/// How a feedback suggestion asks the caller to send it. After a call with
/// a `KEENABLE_*` account variable the bare command would rate it under
/// another key or API: the caller repeats those settings.
fn tell_keenable(overridden: bool) -> &'static str {
    if overridden {
        "tell Keenable with this call's KEENABLE_* settings"
    } else {
        "tell Keenable"
    }
}

/// The `keenable feedback` command for a failed fetch, when the failure is
/// one of `FEEDBACK_NUDGE_ERRORS`. `position` is the URL's 1-based place in
/// a batch; None for a single URL. `overridden`: see `tell_keenable`.
fn fetch_nudge(
    err: &ApiError,
    call_id: Option<&str>,
    position: Option<usize>,
    overridden: bool,
) -> Option<String> {
    let id = call_id?;
    let code = err.code.as_deref()?;
    if !FEEDBACK_NUDGE_ERRORS.contains(&code) {
        return None;
    }
    let result = position
        .map(|n| format!(" --result {id}.{n}:-"))
        .unwrap_or_default();
    Some(format!(
        "If this page should have worked, {}: keenable feedback --fetch {id} --negative{result} --comment \"<what you expected>\"",
        tell_keenable(overridden)
    ))
}

/// The `keenable feedback` command for a search that found nothing.
fn search_nudge(data: &Value, overridden: bool) -> Option<String> {
    nudge_id(data).map(|id| {
        format!(
            "If you expected results, {}: keenable feedback --search {id} --negative --comment \"<what you expected>\"",
            tell_keenable(overridden)
        )
    })
}

/// A single-URL fetch whose page failed: the error, then in `-p` the
/// feedback command when the failure calls for one, then the exit.
fn exit_page_error(
    entry: &Value,
    call_id: Option<&str>,
    authenticated: bool,
    overridden: bool,
    output: Output,
) -> ! {
    let err = page_error(entry);
    match fetch_nudge(&err, call_id, None, overridden).filter(|_| output.is_human()) {
        Some(nudge) => {
            ui::error(&err.display());
            print_error_hints(&err, authenticated);
            ui::command_hint(&nudge);
            eprintln!();
            std::process::exit(err.exit_code());
        }
        None => handle_api_error((err, authenticated), output),
    }
}

/// Display an ApiError according to output mode (pretty, YAML or JSON).
/// The next step comes from `ApiError::hint`, worded for the auth state the
/// request was sent with (a structured `hint` field in YAML and JSON mode).
/// The API's request id is shown too, so users can quote it to support.
pub(crate) fn handle_api_error((err, authenticated): (ApiError, bool), output: Output) -> ! {
    report_api_error(&err, authenticated, output);
    std::process::exit(err.exit_code());
}

fn report_api_error(err: &ApiError, authenticated: bool, output: Output) {
    if output.is_human() {
        ui::error(&err.display());
        print_error_hints(err, authenticated);
        eprintln!();
    } else {
        // YAML or JSON error output for agents (retry_after, request_id,
        // cause and the v1 type/code/fix/docs_url are already fields; `hint`
        // keeps the CLI's wording and repeats `fix` only where the CLI has no
        // hint; `billing_url` comes last, where credits or a key fix it).
        // Both formats carry the same keys.
        if net::verbose() && err.chain.len() > 1 {
            ui::info("Error chain:");
            for (i, msg) in err.chain.iter().enumerate() {
                ui::sub_info(&format!("{}. {}", i + 1, ui::one_line(msg)));
            }
        }
        print_machine(&err.to_machine_value(authenticated), output);
        // One line on stderr too, so a script that reads only stderr (or
        // only checks it) sees the failure (and, on a 429, when to retry);
        // the exit code says which kind.
        ui::error_line(&err.summary_line());
    }
}

/// The lines under a human error headline: the cause, the hint (with
/// `keenable login` colored), where to add credits, the docs link and the
/// request id.
pub(crate) fn print_error_hints(err: &ApiError, authenticated: bool) {
    err.print_cause();
    if let Some(hint) = err.hint(authenticated) {
        let hint = ui::printable(&hint);
        ui::hint(&hint.replace("`keenable login`", &format!("{}", "keenable login".cyan())));
    }
    // Out of credits: where to add them, on its own line. (A keyless
    // 429's way to a higher limit is the login in its hint.)
    if let Some(url) = err.credits_url() {
        ui::hint(&format!("Add credits: {}", ui::one_line(&url)));
    }
    if let Some(url) = &err.docs_url {
        ui::hint(&format!("Docs: {}", ui::one_line(url)));
    }
    if let Some(id) = &err.request_id {
        ui::hint(&format!(
            "Request ID: {} (quote it when contacting support)",
            ui::one_line(id)
        ));
    }
}

/// A mode search accepts (`standard` is the legacy alias of `realtime`).
pub(crate) fn is_search_mode(m: &str) -> bool {
    SEARCH_MODES.contains(&m) || m == LEGACY_STANDARD_MODE
}

/// Read a mode from config, ignoring (with a warning) hand-edited invalid
/// values — they would otherwise pass straight through to the server.
fn config_mode(cfg: &Value, key: &str) -> Option<String> {
    let m = cfg[key].as_str()?;
    if is_search_mode(m) {
        Some(m.to_string())
    } else {
        ui::warning(&format!(
            "Ignoring invalid {} \"{}\" in config (allowed: {})",
            key,
            m,
            SEARCH_MODES.join(", ")
        ));
        None
    }
}

/// The mode sent for a legacy or current mode name ("standard" is sent as
/// "realtime").
fn wire_mode(m: &str) -> String {
    if m == LEGACY_STANDARD_MODE {
        "realtime".to_string()
    } else {
        m.to_string()
    }
}

/// The effective search mode, as sent, in this order: forced_search_mode
/// config, then the `--mode` flag, then default_search_mode config, then
/// none (the server default, including org-level overrides). Also the
/// warning to print when a forced mode drops a different `--mode`; modes
/// are compared as sent, and named as the user wrote them.
fn pick_mode(
    flag: Option<&str>,
    forced: Option<String>,
    default: impl FnOnce() -> Option<String>,
) -> (Option<String>, Option<String>) {
    if let Some(forced) = forced {
        let sent = wire_mode(&forced);
        let ignored = flag.filter(|f| wire_mode(f) != sent).map(|f| {
            format!(
                "--mode {f} ignored: forced_search_mode is {forced} (keenable config unset forced_search_mode)"
            )
        });
        return (Some(sent), ignored);
    }
    (
        flag.map(str::to_string)
            .or_else(default)
            .as_deref()
            .map(wire_mode),
        None,
    )
}

/// `pick_mode` over the saved config.
fn resolve_mode(flag: Option<&str>) -> (Option<String>, Option<String>) {
    let cfg = config::get_config();
    pick_mode(flag, config_mode(&cfg, "forced_search_mode"), || {
        config_mode(&cfg, "default_search_mode")
    })
}

fn build_search_body(
    query: &str,
    mode: Option<&str>,
    filters: &SearchFilters,
    options: &SearchOptions,
) -> Value {
    let mut body = serde_json::Map::new();
    body.insert("query".into(), json!(query));
    if let Some(m) = mode {
        body.insert("mode".into(), json!(m));
    }
    for extra in [options.to_json(), filters.to_json()] {
        if let Value::Object(map) = extra {
            body.extend(map);
        }
    }
    Value::Object(body)
}

pub async fn search(
    query: &str,
    mode: Option<&str>,
    filters: SearchFilters,
    options: SearchOptions,
    output: Output,
    api_key: Option<&str>,
) {
    let (effective_mode, ignored_flag) = resolve_mode(mode);
    if let Some(warning) = ignored_flag {
        if output.is_human() {
            ui::warning(&warning);
        } else {
            ui::warning_line(&warning);
        }
    }

    let body = build_search_body(query, effective_mode.as_deref(), &filters, &options);

    let req = DaemonRequest {
        command: "search".to_string(),
        body: Some(body),
        client_model: resolve_client_model(options.client_model, output),
        ..Default::default()
    };

    let overridden = account_overridden(api_key.is_some());
    let api_key = key_override_or_exit(api_key, output);
    let api_key = api_key.as_deref();
    match execute(&req, api_key).await {
        Ok(mut data) => {
            fold_description_into_snippet(&mut data);
            if output.is_human() {
                // The query may come from stdin: one line, no control characters.
                ui::header(&format!("keenable search \"{}\"", ui::one_line(query)));
                if let Some(warning) = response_warning(&data) {
                    ui::warning(&ui::printable(warning));
                    eprintln!();
                }
                let warnings = response_warnings(&data);
                for warning in &warnings {
                    ui::warning(&ui::printable(warning));
                }
                if !warnings.is_empty() {
                    eprintln!();
                }
                let results = data["results"].as_array().filter(|r| !r.is_empty());
                if let Some(results) = results {
                    // The results go to stdout (so `-p > file` keeps them);
                    // the header, warnings and hints stay on stderr.
                    for (i, result) in results.iter().enumerate() {
                        // Titles, URLs and snippets come from web pages:
                        // never let them drive the terminal.
                        let title = ui::one_line(result["title"].as_str().unwrap_or("Untitled"));
                        let url = ui::one_line(result["url"].as_str().unwrap_or(""));
                        let snippet = result["snippet"].as_str().unwrap_or("");
                        let snippet_flat = ui::one_line(snippet);
                        let snippet_truncated: String = snippet_flat.chars().take(200).collect();

                        let num = format!("{:>2}.", i + 1).dimmed();
                        outln!("   {} {}", num, title.bold());
                        outln!("      {}", url.cyan());
                        if !snippet_truncated.is_empty() {
                            outln!("      {}", snippet_truncated.dimmed());
                        }
                        if let Some(dates) = dates_line(result) {
                            outln!("      {}", ui::one_line(&dates).dimmed());
                        }
                        if let Some(id) = id_text(result) {
                            outln!("      {}", format!("id: {id}").dimmed());
                        }
                        outln!();
                    }
                } else {
                    ui::info("No results found.");
                    if let Some(nudge) = search_nudge(&data, overridden) {
                        ui::command_hint(&nudge);
                    }
                    eprintln!();
                }
                print_footer(balance_line(&data), &data);
                return;
            }
            for warning in response_warnings(&data) {
                ui::warning_line(&warning);
            }
            print_result(&data, output, Shape::Items("results"));
        }
        Err(e) => handle_api_error(*e, output),
    }
}

pub const MAX_FETCH_URLS: usize = 20;

pub const CLIENT_MODEL_ENV: &str = "KEENABLE_CLIENT_MODEL";
const CLIENT_MODEL_MAX_CHARS: usize = 100;

/// Why `id` (already trimmed, not empty) can't be a model id, if it can't:
/// at most 100 characters of letters, digits and `. _ : / @ + -`, starting
/// with a letter or digit, as the API takes it. Placeholders such as
/// `unknown` are left to the API, which ignores them.
fn client_model_problem(id: &str) -> Option<String> {
    let allowed = |c: char| c.is_ascii_alphanumeric() || "._:/@+-".contains(c);
    if id.chars().count() > CLIENT_MODEL_MAX_CHARS {
        Some(format!(
            "must be at most {CLIENT_MODEL_MAX_CHARS} characters"
        ))
    } else if !id.starts_with(|c: char| c.is_ascii_alphanumeric()) || !id.chars().all(allowed) {
        Some(
            "must be a model id that starts with a letter or digit, followed by letters, \
             digits and . _ : / @ + - with no spaces, such as claude-opus-5-5 or gpt-5.5; \
             leave it out when the model's id doesn't fit"
                .into(),
        )
    } else {
        None
    }
}

/// clap value parser for `--client-model`: a value that can't be a model id
/// is a usage error (exit 2).
pub fn parse_client_model(raw: &str) -> Result<String, String> {
    let id = raw.trim();
    if id.is_empty() {
        return Err(
            "is empty; leave --client-model out when you don't know the exact model id".into(),
        );
    }
    match client_model_problem(id) {
        Some(problem) => Err(problem),
        None => Ok(id.to_string()),
    }
}

/// The model id to send: `--client-model`, else `KEENABLE_CLIENT_MODEL`.
/// A blank variable counts as unset; one that can't be a model id is
/// ignored with a warning, so a bad setting never fails every call.
pub(crate) fn resolve_client_model(flag: Option<String>, output: Output) -> Option<String> {
    if flag.is_some() {
        return flag;
    }
    let raw = std::env::var_os(CLIENT_MODEL_ENV)?;
    let raw = raw.to_string_lossy();
    let id = raw.trim();
    if id.is_empty() {
        return None;
    }
    match client_model_problem(id) {
        None => Some(id.to_string()),
        Some(problem) => {
            let warning = format!("ignoring {CLIENT_MODEL_ENV}: it {problem}");
            if output.is_human() {
                ui::warning(&warning);
            } else {
                ui::warning_line(&warning);
            }
            None
        }
    }
}

/// clap value parser for the search query: one that is empty after
/// trimming is a usage error (exit 2) instead of a round trip to the API.
pub fn parse_query(raw: &str) -> Result<String, String> {
    if raw.trim().is_empty() {
        return Err(
            "the search query is empty (pass a query, or \"-\" to read it from stdin)".into(),
        );
    }
    Ok(raw.to_string())
}

/// An absolute http(s) URL, else why not, with any credentials in the URL
/// shown as `***`. Only this much is checked here; everything else about a
/// URL is the server's call. Not a clap value parser: clap would echo the
/// raw value, credentials and all.
pub fn check_fetch_url(url: &str) -> Result<(), String> {
    let shown = shown_url(url);
    match reqwest::Url::parse(url) {
        Ok(u) if matches!(u.scheme(), "http" | "https") => Ok(()),
        // The parsed scheme is never echoed: in `alice:secret@host` it is
        // the user name. The masked URL shows a real scheme anyway.
        Ok(_) => Err(format!(
            "\"{shown}\" is not an http or https URL; pass an absolute http:// or https:// URL"
        )),
        // A bare host such as example.com/page: suggest the scheme, if that
        // makes a URL.
        Err(_) if !url.contains("://") && looks_like_host(url) => Err(format!(
            "\"{shown}\" is not an absolute URL (did you mean https://{shown}?)"
        )),
        Err(e) => Err(format!(
            "\"{shown}\" is not a valid URL ({e}); pass an absolute http:// or https:// URL"
        )),
    }
}

/// Whether `https://` + `raw` is a URL with a dotted host.
fn looks_like_host(raw: &str) -> bool {
    reqwest::Url::parse(&format!("https://{raw}"))
        .ok()
        .and_then(|u| u.host_str().map(|h| h.contains('.')))
        .unwrap_or(false)
}

/// `url` for an error message: everything before an `@` (before any `?` or
/// `#`) may be a user and password, so it becomes `***@`, after any
/// `scheme://` or `//`. A path with an `@` is masked too, which is fine in
/// an error message.
fn shown_url(url: &str) -> String {
    // Only the part before the query or fragment can hold credentials; a
    // `://` or `@` after it belongs to the query.
    let end = url.find(['?', '#']).unwrap_or(url.len());
    let head = &url[..end];
    // Kept as is: a leading `scheme://` (RFC 3986 scheme characters from
    // the first one) or `//`. A `://` anywhere else is part of the path.
    let scheme_end = head.find("://").filter(|&i| {
        head[..i].starts_with(|c: char| c.is_ascii_alphabetic())
            && head[..i]
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
    });
    let start = match scheme_end {
        Some(i) => i + 3,
        None if head.starts_with("//") => 2,
        None => 0,
    };
    match head[start..].rfind('@') {
        Some(at) => format!("{}***@{}", &url[..start], &url[start + at + 1..]),
        None => url.to_string(),
    }
}
const MAX_AGE_HOURS_LIMIT: f64 = 720.0;
/// `--max-age-hours -1`: read only Keenable's stored copy, never the live page.
pub const STORED_COPY_ONLY: f64 = -1.0;

/// `--max-age-hours`: exactly -1 (stored copy only), or a finite number of
/// hours from 0 to 720, fractions allowed.
pub fn parse_max_age_hours(raw: &str) -> Result<f64, String> {
    let hours: f64 = raw
        .trim()
        .parse()
        .map_err(|_| format!("`{raw}` is not a number of hours"))?;
    if hours == STORED_COPY_ONLY {
        return Ok(STORED_COPY_ONLY);
    }
    if !hours.is_finite() || !(0.0..=MAX_AGE_HOURS_LIMIT).contains(&hours) {
        return Err(format!(
            "must be -1 (stored copy only) or a number of hours from 0 to {MAX_AGE_HOURS_LIMIT}"
        ));
    }
    Ok(hours)
}

/// `--schema`: a JSON object given inline, or `@path` to read it from a file.
pub fn parse_schema(raw: &str) -> Result<Value, String> {
    let text = match raw.strip_prefix('@') {
        Some(path) => std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read schema file `{path}`: {e}"))?,
        None => raw.to_string(),
    };
    let schema: Value = serde_json::from_str(&text).map_err(|e| format!("not valid JSON: {e}"))?;
    if !schema.is_object() {
        return Err("must be a JSON object (a JSON Schema whose root is an object)".into());
    }
    Ok(schema)
}

/// `keenable fetch` options. Unset ones are left to the server default.
#[derive(Default)]
pub struct FetchOptions {
    pub max_chars: Option<u64>,
    pub prompt: Option<String>,
    pub max_age_hours: Option<f64>,
    pub schema: Option<Value>,
    pub links: Option<u64>,
    pub images: Option<u64>,
    pub session_id: Option<String>,
    /// The model making the call (`--client-model`), sent as a header.
    pub client_model: Option<String>,
}

fn hours_json(hours: f64) -> Value {
    if hours.fract() == 0.0 {
        json!(hours as i64)
    } else {
        json!(hours)
    }
}

impl FetchOptions {
    fn post_body(&self, urls: &[String]) -> Value {
        let mut content = serde_json::Map::new();
        if let Some(n) = self.max_chars {
            content.insert("max_chars".into(), json!(n));
        }
        if let Some(p) = &self.prompt {
            content.insert("prompt".into(), json!(p));
        }
        if let Some(s) = &self.schema {
            content.insert("schema".into(), s.clone());
        }
        if let Some(n) = self.links {
            content.insert("links".into(), json!(n));
        }
        if let Some(n) = self.images {
            content.insert("images".into(), json!(n));
        }
        let mut body = serde_json::Map::new();
        body.insert("urls".into(), json!(urls));
        if !content.is_empty() {
            body.insert("content".into(), Value::Object(content));
        }
        if let Some(h) = self.max_age_hours {
            body.insert("retrieval".into(), json!({"max_age_hours": hours_json(h)}));
        }
        Value::Object(body)
    }

    /// What this call asks for that the keyless route does not take.
    fn needs_key(&self, urls: &[String]) -> Vec<&'static str> {
        let mut needs = Vec::new();
        if urls.len() > 1 {
            needs.push("more than one URL");
        }
        if self.schema.is_some() {
            needs.push("--schema");
        }
        if self.links.is_some() {
            needs.push("--links");
        }
        if self.images.is_some() {
            needs.push("--images");
        }
        needs
    }

    fn keyless_request(self, url: &str) -> DaemonRequest {
        let body = self.post_body(&[url.to_string()]);
        DaemonRequest {
            command: "fetch".to_string(),
            body: Some(body),
            keyless: true,
            session_id: self.session_id,
            client_model: self.client_model,
            ..Default::default()
        }
    }

    fn keyed_request(self, urls: &[String]) -> DaemonRequest {
        DaemonRequest {
            command: "fetch".to_string(),
            body: Some(self.post_body(urls)),
            session_id: self.session_id,
            client_model: self.client_model,
            ..Default::default()
        }
    }
}

fn key_required(needs: &[&str]) -> ApiError {
    ApiError {
        error: "API key required".into(),
        message: Some(format!("Not available without a key: {}.", needs.join(", "))),
        transport_hint: Some(
            "Log in with `keenable login`, or set KEENABLE_API_KEY. Without a key, fetch takes one URL with --max-chars, --prompt and --max-age-hours."
                .into(),
        ),
        ..Default::default()
    }
}

/// The CLI's usage error code, as clap uses for invalid arguments.
const EXIT_INVALID_ARGUMENTS: i32 = 2;

fn normalize_page(page: &mut Value) {
    if let Some(obj) = page.as_object_mut() {
        obj.remove("description");
    }
    normalize_fetch_dates(page);
    mark_truncated(page);
}

fn is_page_error(entry: &Value) -> bool {
    entry.get("error").is_some_and(Value::is_object)
}

/// A failed page from a POST /v1/fetch result, as the error that URL
/// alone would have returned.
fn page_error(entry: &Value) -> ApiError {
    let body = &entry["error"];
    let text = |key: &str| body[key].as_str().map(str::to_string);
    ApiError {
        status: body["status"].as_u64().unwrap_or(0) as u16,
        error: text("error").unwrap_or_else(|| "Request failed".into()),
        message: text("message"),
        retry_after: body["retry_after_seconds"]
            .as_u64()
            .or_else(|| body["retryAfter"].as_u64()),
        ..Default::default()
    }
    .with_v1_fields(body)
}

/// The exit code most failed pages share; the first one seen on a tie.
fn dominant_exit_code(errors: &[ApiError]) -> i32 {
    let codes: Vec<i32> = errors.iter().map(ApiError::exit_code).collect();
    let count = |c: i32| codes.iter().filter(|&&x| x == c).count();
    codes
        .iter()
        .copied()
        .fold(None, |best: Option<i32>, c| match best {
            Some(b) if count(b) >= count(c) => Some(b),
            _ => Some(c),
        })
        .unwrap_or(crate::api::exit_code::ERROR)
}

/// Pretty-mode balance line for a batch. Servers from backend #951 on send
/// one call-level `usage`; older ones put a `usage` on each page, so take the
/// lowest balance any page reported, then the lowest credits left, and only
/// then any call-level credits.
fn batch_balance_line(data: &Value, pages: &[Value]) -> Option<String> {
    if money_amount(&data["usage"]["balance"]).is_some() {
        return balance_line(data);
    }
    let lowest_balance = pages
        .iter()
        .filter_map(|p| Some((money_amount(&p["usage"]["balance"])?, p)))
        .min_by(|(a, _), (b, _)| cmp_decimal(a, b));
    let lowest_credits = || {
        pages
            .iter()
            .filter_map(|p| Some((p["usage"]["credits_remaining"].as_f64()?, p)))
            .min_by(|(a, _), (b, _)| a.total_cmp(b))
    };
    let page = lowest_balance
        .map(|(_, p)| p)
        .or_else(|| lowest_credits().map(|(_, p)| p));
    page.and_then(balance_line).or_else(|| balance_line(data))
}

/// One fetched page in pretty mode: the page itself (title, URL, dates,
/// content, structured answer, links, images) on stdout; warnings and hints
/// about it on stderr.
fn print_page(page: &Value) {
    let title = ui::one_line(page["title"].as_str().unwrap_or("Untitled"));
    let url = ui::one_line(page["url"].as_str().unwrap_or(""));
    let content = ui::printable(page["content"].as_str().unwrap_or(""));
    outln!("   {} {}", title.bold(), url.cyan());
    if let Some(dates) = dates_line(page) {
        outln!("   {}", ui::one_line(&dates).dimmed());
    }
    for (key, label) in [("image", "image"), ("favicon", "favicon")] {
        if let Some(url) = page[key].as_str().filter(|u| !u.is_empty()) {
            outln!("   {}", format!("{label}: {}", ui::one_line(url)).dimmed());
        }
    }
    if page["stale"].as_bool() == Some(true) {
        ui::warning("Older stored copy: a fresh read failed.");
    }
    outln!("   {}", "─".repeat(60).dimmed());
    ui::out_indented(&content, "   ");
    outln!();
    if let Some(structured) = page.get("structured").filter(|v| !v.is_null()) {
        outln!("   {}", "Structured".bold());
        let text = serde_json::to_string_pretty(structured).unwrap_or_default();
        ui::out_indented(&ui::printable(&text), "   ");
        outln!();
    }
    if let Some(err) = page.get("answer_error").filter(|v| v.is_object()) {
        let message = err["message"].as_str().unwrap_or("no answer");
        let code = err["code"].as_str().unwrap_or("");
        ui::warning(&ui::one_line(&format!(
            "No structured answer: {message} ({code})"
        )));
        eprintln!();
    }
    for (key, label, text_key) in [("links", "Links", "text"), ("images", "Images", "alt")] {
        let Some(items) = page[key].as_array().filter(|a| !a.is_empty()) else {
            continue;
        };
        outln!("   {}", format!("{label} ({})", items.len()).bold());
        for item in items {
            let url = ui::one_line(item["url"].as_str().unwrap_or(""));
            match item[text_key]
                .as_str()
                .map(ui::one_line)
                .filter(|t| !t.is_empty())
            {
                Some(text) => outln!("   {}  {}", url.cyan(), text.dimmed()),
                None => outln!("   {}", url.cyan()),
            }
        }
        outln!();
    }
    if page["truncated"].as_bool() == Some(true) {
        ui::hint("Content was truncated; pass a larger --max-chars for more.");
        eprintln!();
    }
}

fn print_single_page(page: &Value, output: Output) {
    if output.is_machine() {
        print_result(page, output, Shape::Object);
        return;
    }
    ui::header("keenable fetch");
    print_page(page);
    print_footer(balance_line(page), page);
}

/// The balance and the call's `id` under a pretty-mode answer, on stderr.
fn print_footer(balance: Option<String>, data: &Value) {
    let lines: Vec<String> = [balance, call_id_line(data)]
        .into_iter()
        .flatten()
        .collect();
    for line in &lines {
        ui::hint(line);
    }
    if !lines.is_empty() {
        eprintln!();
    }
}

/// The only page of a single-URL fetch answer, with the call-level `usage`
/// (backend #951 on) added when the page has none of its own (older servers
/// sent one per page) and the call's `id`, so YAML and `-p` still
/// show both when only the page is printed. None when that result is not a
/// page object.
fn single_page_with_call_usage(mut data: Value) -> Option<Value> {
    let mut page = data["results"][0].take();
    let call_usage = data["usage"].take();
    let fields = page.as_object_mut()?;
    if !fields.contains_key("usage") && call_usage.is_object() {
        fields.insert("usage".into(), call_usage);
    }
    add_call_id(fields, &mut data);
    Some(page)
}

/// Puts the call's top-level `id` on the printed page, in place of the
/// page's own result id (`<call id>.1`): `keenable feedback --fetch` takes
/// the call's id, and one page needs no result label. A page keeps its own
/// `id` when the call sent none.
fn add_call_id(page: &mut serde_json::Map<String, Value>, data: &mut Value) {
    let id = data["id"].take();
    if id.is_string() {
        page.insert("id".into(), id);
    }
}

fn malformed_response(message: &str) -> ApiError {
    ApiError {
        error: "Failed to parse response".into(),
        message: Some(message.into()),
        ..Default::default()
    }
}

fn missing_results() -> ApiError {
    malformed_response("The response has no `results` list.")
}

fn not_a_page() -> ApiError {
    malformed_response("The fetched result is not a page object.")
}

pub async fn fetch(urls: &[String], options: FetchOptions, output: Output, api_key: Option<&str>) {
    let mut options = options;
    options.client_model = resolve_client_model(options.client_model.take(), output);
    let overridden = account_overridden(api_key.is_some());
    let api_key = key_override_or_exit(api_key, output);
    let keyed = api_key.is_some() || !matches!(config::stored_key(), config::StoredKey::None);
    let api_key = api_key.as_deref();

    if !keyed {
        let needs = options.needs_key(urls);
        if !needs.is_empty() {
            report_api_error(&key_required(&needs), false, output);
            std::process::exit(EXIT_INVALID_ARGUMENTS);
        }
        let Some(url) = urls.first() else {
            return;
        };
        let mut data = match execute(&options.keyless_request(url), api_key).await {
            Ok(data) => data,
            Err(e) => handle_api_error(*e, output),
        };
        let Some(mut page) = data
            .get_mut("results")
            .and_then(Value::as_array_mut)
            .and_then(|r| r.first_mut())
            .map(Value::take)
        else {
            handle_api_error((missing_results(), false), output);
        };
        if is_page_error(&page) {
            exit_page_error(&page, nudge_id(&data), false, overridden, output);
        }
        let Some(fields) = page.as_object_mut() else {
            handle_api_error((not_a_page(), false), output);
        };
        add_call_id(fields, &mut data);
        normalize_page(&mut page);
        print_single_page(&page, output);
        return;
    }

    let mut data = match execute(&options.keyed_request(urls), api_key).await {
        Ok(data) => data,
        Err(e) => handle_api_error(*e, output),
    };
    let Some(results) = data.get_mut("results").and_then(Value::as_array_mut) else {
        handle_api_error((missing_results(), true), output);
    };
    for entry in results.iter_mut().filter(|e| !is_page_error(e)) {
        normalize_page(entry);
    }
    let results = data["results"].as_array().map_or(&[][..], Vec::as_slice);

    if let [only] = results {
        if is_page_error(only) {
            exit_page_error(only, nudge_id(&data), true, overridden, output);
        }
        let Some(page) = single_page_with_call_usage(data) else {
            handle_api_error((not_a_page(), true), output);
        };
        print_single_page(&page, output);
        return;
    }

    let errors: Vec<ApiError> = results
        .iter()
        .filter(|e| is_page_error(e))
        .map(page_error)
        .collect();
    let all_failed = !results.is_empty() && errors.len() == results.len();

    if output.is_human() {
        ui::header(&format!("keenable fetch ({} URLs)", results.len()));
        for (i, entry) in results.iter().enumerate() {
            let label = match id_text(entry) {
                Some(id) => format!("[{}/{}] id: {id}", i + 1, results.len()),
                None => format!("[{}/{}]", i + 1, results.len()),
            };
            outln!("   {}", label.dimmed());
            if is_page_error(entry) {
                let err = page_error(entry);
                let url = ui::one_line(entry["url"].as_str().unwrap_or(""));
                // A short line on stdout too, so `-p > file` says which URL
                // this slot was and that it failed: the error code (or title)
                // only. The message, hint and details stay on stderr.
                let what = err.code.as_deref().unwrap_or(&err.error);
                outln!("   {url}: failed ({})", ui::one_line(what));
                outln!();
                ui::error(&format!("{url}: {}", err.display()));
                if let Some(hint) = err.hint(true) {
                    ui::hint(&ui::printable(&hint));
                }
                if let Some(nudge) = fetch_nudge(&err, nudge_id(&data), Some(i + 1), overridden) {
                    ui::command_hint(&nudge);
                }
                eprintln!();
            } else {
                print_page(entry);
            }
        }
        print_footer(batch_balance_line(&data, results), &data);
        if all_failed {
            ui::error(&format!("All {} URLs failed.", results.len()));
            eprintln!();
        }
    } else {
        if all_failed {
            // A failed call: errors are never filtered.
            print_machine(&data, output);
        } else {
            print_result(&data, output, Shape::Pages);
        }
        if all_failed {
            ui::error_line(&format!("all {} URLs failed", errors.len()));
        }
    }
    if all_failed {
        std::process::exit(dominant_exit_code(&errors));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONSOLE: &str = "(https://keenable.ai/console)";

    #[test]
    fn client_model_takes_real_model_ids_trimmed() {
        for id in [
            "claude-opus-5-5",
            "gpt-5.5",
            "anthropic/claude-sonnet-4.5",
            "us.anthropic.claude-opus-4-5-20251101-v1:0",
            "claude-opus-4-5@20251101",
            "llama3.1:8b",
        ] {
            assert_eq!(parse_client_model(&format!(" {id} ")).as_deref(), Ok(id));
        }
        assert!(parse_client_model(&"a".repeat(100)).is_ok());
    }

    #[test]
    fn client_model_refuses_what_cannot_be_a_model_id() {
        assert!(
            parse_client_model("  ")
                .unwrap_err()
                .contains("leave --client-model out")
        );
        assert!(
            parse_client_model(&"a".repeat(101))
                .unwrap_err()
                .contains("at most 100")
        );
        for bad in [
            "Claude Opus 4.5",
            "-gpt-5",
            "\"gpt-5\"",
            "gpt-5\tmini",
            "gpt-5é",
        ] {
            assert!(
                parse_client_model(bad).unwrap_err().contains("no spaces"),
                "{bad:?} should be refused"
            );
        }
    }

    #[test]
    fn the_client_model_flag_wins_over_the_environment() {
        assert_eq!(
            resolve_client_model(Some("gpt-5.5".into()), Output::Json).as_deref(),
            Some("gpt-5.5")
        );
    }

    #[test]
    fn fetch_requests_carry_the_client_model() {
        let options = || FetchOptions {
            client_model: Some("gpt-5.5".into()),
            ..Default::default()
        };
        assert_eq!(
            options()
                .keyed_request(&["https://a.example/".into()])
                .client_model
                .as_deref(),
            Some("gpt-5.5")
        );
        assert_eq!(
            options()
                .keyless_request("https://a.example/")
                .client_model
                .as_deref(),
            Some("gpt-5.5")
        );
    }
    #[test]
    fn an_empty_query_is_refused_and_any_other_kept_as_given() {
        for q in ["", " ", "\t\n"] {
            assert!(parse_query(q).unwrap_err().contains("empty"), "{q:?}");
        }
        assert_eq!(parse_query(" rust ").unwrap(), " rust ");
        assert_eq!(parse_query("-").unwrap(), "-");
    }

    #[test]
    fn only_absolute_http_urls_are_fetch_urls() {
        for ok in [
            "https://example.com",
            "http://a.b/c?d#e",
            "HTTPS://EXAMPLE.COM/x",
        ] {
            assert_eq!(check_fetch_url(ok), Ok(()), "{ok}");
        }
        let err = |u: &str| check_fetch_url(u).unwrap_err();
        assert!(err("example.com/page").contains("did you mean https://example.com/page?"));
        assert!(err("not-a-url").contains("not a valid URL"));
        // A suggestion only when it would itself be a URL.
        assert!(!err("not a host.com").contains("did you mean"));
        assert!(
            err("ftp://example.com").contains("\"ftp://example.com\" is not an http or https URL")
        );
        assert!(err("mailto:a@b.c").contains("not an http or https URL"));
        assert!(err("https://").contains("not a valid URL"));
        assert!(err("-").contains("not"));
    }

    #[test]
    fn credentials_never_appear_in_url_errors() {
        for (url, shown) in [
            (
                "ftp://alice:secret@example.com/f",
                "ftp://***@example.com/f",
            ),
            ("alice:secret@example.com/f", "***@example.com/f"),
            (
                "https://alice:secret@exa mple.com",
                "https://***@exa mple.com",
            ),
            ("//alice:secret@example.com/file", "//***@example.com/file"),
            (
                "alice:secret@example.com/archive/https://mirror.example",
                "***@example.com/archive/https://mirror.example",
            ),
            (
                "//alice:secret@example.com/?next=https://example.org",
                "//***@example.com/?next=https://example.org",
            ),
            (
                "//alice:secret@example.com/archive/https://mirror.example",
                "//***@example.com/archive/https://mirror.example",
            ),
            (
                "ftp://alice:secret@example.com/#x://y@z",
                "ftp://***@example.com/#x://y@z",
            ),
            ("alice:sec/ret@example.com", "***@example.com"),
        ] {
            let msg = check_fetch_url(url).unwrap_err();
            assert!(!msg.contains("secret") && !msg.contains("alice"), "{msg}");
            assert!(msg.contains(shown), "{msg}");
        }
    }

    #[test]
    fn credits_left_shows_on_servers_without_a_balance() {
        let line = |v: Value| balance_line(&v);
        assert_eq!(
            line(json!({"usage": {"credits_remaining": 99120}})).as_deref(),
            Some("Credits left: 99120 (https://keenable.ai/console)")
        );
        assert_eq!(
            line(json!({"usage": {"credits_remaining": 12.345}})).as_deref(),
            Some("Credits left: 12.35 (https://keenable.ai/console)")
        );
        assert_eq!(
            line(json!({"usage": {"credits_remaining": -3}})).as_deref(),
            Some("Credits left: -3 (https://keenable.ai/console)")
        );
        assert_eq!(line(json!({"usage": {"credits": 1}})), None);
        assert_eq!(line(json!({"results": []})), None);
        // An empty search still carries the balance, and pretty mode prints
        // it after "No results found." (no early return).
        assert_eq!(
            line(json!({"results": [], "usage": {"credits_remaining": 5}})).as_deref(),
            Some("Credits left: 5 (https://keenable.ai/console)")
        );
    }

    #[test]
    fn balance_line_reads_every_usage_shape() {
        let line = |v: Value| balance_line(&v);
        let want = |amount: &str| Some(format!("Balance left: {amount} {CONSOLE}"));
        // A: today's server, numeric amount with amount_decimal.
        let a = json!({"usage": {
            "sku": "search.pro", "amount": 1, "credits": 1, "paid": true,
            "credits_remaining": 99999,
            "cost": {"amount": 0.004, "amount_decimal": "0.004", "currency": "usd"},
            "balance": {"amount": 399.996, "amount_decimal": "399.996", "currency": "usd"},
        }});
        assert_eq!(line(a), want("$399.996"));
        // A whole-number amount is exact, so it is read without amount_decimal.
        let whole: Value =
            serde_json::from_str(r#"{"usage": {"balance": {"amount": 12}}}"#).unwrap();
        assert_eq!(line(whole), want("$12"));
        // A fractional numeric amount alone is not read: decoded through f64,
        // its digits may not be the server's (0.30000000000000001 reads as 0.3).
        let raw = r#"{"usage": {"balance": {"amount": 0.30000000000000001, "currency": "usd"}}}"#;
        let bare: Value = serde_json::from_str(raw).unwrap();
        assert_eq!(line(bare), None);
        let raw =
            r#"{"usage": {"credits_remaining": 75, "balance": {"amount": 0.30000000000000001}}}"#;
        let with_credits: Value = serde_json::from_str(raw).unwrap();
        assert_eq!(
            line(with_credits),
            Some(format!("Credits left: 75 {CONSOLE}"))
        );
        // B: backend #947, string amount, credits_remaining still sent.
        let b = json!({"usage": {
            "sku": "search.pro", "amount": 1, "credits": 1, "paid": true,
            "credits_remaining": 99999,
            "cost": {"amount": "0.004", "currency": "usd"},
            "balance": {"amount": "399.996", "currency": "usd"},
        }});
        assert_eq!(line(b), want("$399.996"));
        // C: backend #951, items/total/balance, no credits_remaining.
        let c = json!({"usage": {
            "items": [{"sku": "search.pro", "quantity": 1,
                       "price": {"amount": "0.004", "currency": "usd"}}],
            "total": {"amount": "0.004", "currency": "usd"},
            "balance": {"amount": "396.48", "currency": "usd"},
        }});
        assert_eq!(line(c), want("$396.48"));
        // Exact strings are printed as sent: no float rounding or padding.
        let exact = json!({"usage": {"balance": {"amount": "0.1000000000000000055511151231257827", "currency": "usd"}}});
        assert_eq!(line(exact), want("$0.1000000000000000055511151231257827"));
        let negative = json!({"usage": {"balance": {"amount": "-3.5", "currency": "usd"}}});
        assert_eq!(line(negative), want("-$3.5"));
        let eur = json!({"usage": {"balance": {"amount": "7", "currency": "eur"}}});
        assert_eq!(line(eur), want("7 EUR"));
        // C without a balance (it couldn't be read): no line.
        let unread =
            json!({"usage": {"items": [], "total": {"amount": "0.004", "currency": "usd"}}});
        assert_eq!(line(unread), None);
        // Keyless: no usage, no line.
        assert_eq!(line(json!({"results": []})), None);
    }

    #[test]
    fn a_malformed_balance_falls_back_to_credits_left() {
        for amount in [
            json!("1e3"),
            json!("$5"),
            json!("5\u{1b}[31m"),
            json!(""),
            json!(null),
            json!(true),
        ] {
            let data = json!({"usage": {
                "balance": {"amount": amount, "currency": "usd"},
                "credits_remaining": 4,
            }});
            assert_eq!(
                balance_line(&data).as_deref(),
                Some("Credits left: 4 (https://keenable.ai/console)"),
                "{amount}"
            );
        }
    }

    #[test]
    fn decimals_compare_exactly() {
        use std::cmp::Ordering::*;
        for (a, b, want) in [
            ("1", "1.0", Equal),
            ("0.0", "-0", Equal),
            ("10", "9.999", Greater),
            ("0.1", "0.09", Greater),
            ("-1", "0", Less),
            ("-2.5", "-2.25", Less),
            ("007.5", "7.50", Equal),
            ("0.30000000000000001", "0.3", Greater),
        ] {
            assert_eq!(cmp_decimal(a, b), want, "{a} vs {b}");
        }
    }

    fn filters() -> SearchFilters {
        SearchFilters {
            site: None,
            exclude_domains: vec![],
            acquired_after: None,
            acquired_before: None,
            published_after: None,
            published_before: None,
            query_time: None,
        }
    }

    #[test]
    fn to_json_omits_unset_filters() {
        assert!(filters().to_json().as_object().unwrap().is_empty());
    }

    #[test]
    fn to_json_includes_only_set_filters() {
        let f = SearchFilters {
            site: Some("docs.rs".into()),
            published_after: Some("2024-01-01".into()),
            query_time: Some("2024-06-01T00:00:00Z".into()),
            ..filters()
        };
        let v = f.to_json();
        assert_eq!(v["site"], json!("docs.rs"));
        assert_eq!(v["published_after"], json!("2024-01-01"));
        assert_eq!(v["query_time"], json!("2024-06-01T00:00:00Z"));
        assert!(v.get("acquired_after").is_none());
        assert!(v.get("published_before").is_none());
    }

    #[test]
    fn to_json_omits_an_empty_exclude_list() {
        let v = filters().to_json();
        assert!(v.get("exclude_domains").is_none());
    }

    #[test]
    fn to_json_serializes_exclude_domains_as_an_array() {
        let f = SearchFilters {
            exclude_domains: vec!["blogs.un.org".into(), "spam.com".into()],
            ..filters()
        };
        let v = f.to_json();
        assert_eq!(v["exclude_domains"], json!(["blogs.un.org", "spam.com"]));
        assert!(v.get("site").is_none());
    }

    #[test]
    fn search_options_omit_unset_fields() {
        assert!(
            SearchOptions::default()
                .to_json()
                .as_object()
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn search_options_send_a_trimmed_objective_only_when_it_has_text() {
        let with = SearchOptions {
            objective: Some("  Find the 2024 CBP count for NAICS 812112.  ".into()),
            ..Default::default()
        }
        .to_json();
        assert_eq!(
            with,
            json!({"objective": "Find the 2024 CBP count for NAICS 812112."})
        );

        for blank in [None, Some(String::new()), Some("   ".to_string())] {
            let without = SearchOptions {
                objective: blank,
                ..Default::default()
            }
            .to_json();
            assert!(without.as_object().unwrap().is_empty());
        }
    }

    #[test]
    fn search_options_include_session() {
        let v = SearchOptions {
            snippet_max_length: Some(500),
            max_results: Some(5),
            session_id: Some("sess-1".into()),
            ..Default::default()
        }
        .to_json();
        assert_eq!(
            v,
            json!({
                "snippet_max_length": 500,
                "max_results": 5,
                "session_id": "sess-1",
            })
        );
    }

    #[test]
    fn forced_mode_wins_and_warns_only_when_it_drops_a_different_flag() {
        let some = |m: &str| Some(m.to_string());
        let no_default = || None;
        let warning = "--mode realtime ignored: forced_search_mode is pro (keenable config unset forced_search_mode)";
        assert_eq!(
            pick_mode(Some("realtime"), some("pro"), no_default),
            (some("pro"), some(warning))
        );
        // Same mode, or a legacy name that maps to it: nothing to warn about.
        assert_eq!(
            pick_mode(Some("pro"), some("pro"), no_default),
            (some("pro"), None)
        );
        assert_eq!(
            pick_mode(Some("standard"), some("realtime"), no_default),
            (some("realtime"), None)
        );
        assert_eq!(
            pick_mode(Some("realtime"), some("standard"), no_default),
            (some("realtime"), None)
        );
        // Named as written, compared as sent.
        assert_eq!(
            pick_mode(Some("standard"), some("pro"), no_default)
                .1
                .unwrap(),
            "--mode standard ignored: forced_search_mode is pro (keenable config unset forced_search_mode)"
        );
        assert_eq!(
            pick_mode(Some("pro"), some("standard"), no_default),
            (
                some("realtime"),
                some(
                    "--mode pro ignored: forced_search_mode is standard (keenable config unset forced_search_mode)"
                )
            )
        );
        // No --mode: the forced mode applies silently.
        assert_eq!(
            pick_mode(None, some("pro"), no_default),
            (some("pro"), None)
        );
    }

    #[test]
    fn without_a_forced_mode_the_flag_then_the_default_apply() {
        let some = |m: &str| Some(m.to_string());
        assert_eq!(
            pick_mode(Some("pro"), None, || some("realtime")),
            (some("pro"), None)
        );
        assert_eq!(
            pick_mode(None, None, || some("standard")),
            (some("realtime"), None)
        );
        assert_eq!(pick_mode(None, None, || None), (None, None));
    }

    #[test]
    fn config_mode_accepts_valid_and_legacy_standard() {
        assert_eq!(
            config_mode(&json!({"m": "pro"}), "m").as_deref(),
            Some("pro")
        );
        assert_eq!(
            config_mode(&json!({"m": "realtime"}), "m").as_deref(),
            Some("realtime")
        );
        // "standard" is the legacy alias and is accepted here (mapped later).
        assert_eq!(
            config_mode(&json!({"m": "standard"}), "m").as_deref(),
            Some("standard")
        );
    }

    fn daemon_403(data: Value) -> daemon::DaemonResponse {
        daemon::DaemonResponse {
            ok: false,
            data: Some(data),
            error: None,
        }
    }

    fn daemon_err(data: Option<Value>) -> daemon::DaemonResponse {
        daemon::DaemonResponse {
            ok: false,
            data,
            error: Some("x".into()),
        }
    }

    #[test]
    fn daemon_transport_failures_retry_directly_except_timeouts() {
        let search = DaemonRequest {
            command: "search".into(),
            body: Some(json!({"query": "q"})),
            ..Default::default()
        };
        assert!(retry_directly(
            &search,
            &daemon_err(Some(
                json!({"error": "Request failed", "status": 0, "transport": true, "timeout": false})
            ))
        ));
        assert!(!retry_directly(
            &search,
            &daemon_err(Some(
                json!({"error": "Request failed", "status": 0, "transport": true, "timeout": true})
            ))
        ));
        // API errors are answers, not network trouble.
        assert!(!retry_directly(
            &search,
            &daemon_err(Some(json!({"error": "Too many requests", "status": 429})))
        ));
        // Older daemons sent transport errors as a bare string.
        assert!(retry_directly(&search, &daemon_err(None)));
    }

    #[test]
    fn keyed_fetch_is_not_resent_after_a_transport_error() {
        let keyed = FetchOptions::default().keyed_request(&["https://a.example/".into()]);
        let transport = || {
            daemon_err(Some(
                json!({"error": "Request failed", "status": 0, "transport": true, "timeout": false}),
            ))
        };
        assert!(!retry_directly(&keyed, &transport()));
        let keyless = DaemonRequest {
            command: "fetch".into(),
            body: Some(json!({"urls": ["https://a.example/"]})),
            keyless: true,
            ..Default::default()
        };
        assert!(retry_directly(&keyless, &transport()));
        assert!(retry_directly(&keyed, &daemon_err(None)));
    }

    #[test]
    fn daemon_errors_keep_cause_and_hint() {
        let (err, _) = *daemon_response_to_api_error(daemon_err(Some(json!({
            "error": "Request failed",
            "message": "error sending request",
            "cause": "client error (Connect) → invalid peer certificate: UnknownIssuer",
            "hint": "set SSL_CERT_FILE",
            "status": 0,
            "transport": true,
            "timeout": false,
        }))));
        assert_eq!(err.transport_hint.as_deref(), Some("set SSL_CERT_FILE"));
        assert_eq!(
            err.chain,
            vec![
                "error sending request",
                "client error (Connect)",
                "invalid peer certificate: UnknownIssuer"
            ]
        );
        assert!(err.transport && !err.timeout);
    }

    #[test]
    fn daemon_error_hint_follows_the_auth_state_it_was_sent_with() {
        let forbidden = json!({"status": 403, "error": "Forbidden", "message": "no"});
        let mut keyed = forbidden.clone();
        keyed["authenticated"] = json!(true);
        let (err, authed) = *daemon_response_to_api_error(daemon_403(keyed));
        assert!(authed);
        assert_eq!(err.status, 403);
        assert!(err.hint(authed).unwrap().contains("revoked"));

        let mut anon = forbidden;
        anon["authenticated"] = json!(false);
        let (err, authed) = *daemon_response_to_api_error(daemon_403(anon));
        assert!(!authed);
        assert!(!err.hint(authed).unwrap().contains("revoked"));
    }

    /// The daemon forwards `to_yaml_value`, so the v1 fields survive the
    /// round trip; the hint stays the CLI's own (`keenable login` on a 401).
    #[test]
    fn daemon_error_keeps_the_v1_fields() {
        let sent = ApiError {
            status: 401,
            error: "Authentication failed".into(),
            message: Some("Invalid API key.".into()),
            request_id: Some("req-1".into()),
            ..Default::default()
        }
        .with_v1_fields(&json!({
            "type": "authentication_error",
            "code": "invalid_api_key",
            "fix": "Copy the full key and retry.",
            "docs_url": "https://docs.keenable.ai/errors#invalid-api-key",
        }));
        let mut data = sent.to_yaml_value();
        data["status"] = json!(401);
        data["authenticated"] = json!(true);
        let (err, authed) = *daemon_response_to_api_error(daemon_403(data));
        assert_eq!(err.to_yaml_value(), sent.to_yaml_value());
        assert_eq!(err.fix.as_deref(), Some("Copy the full key and retry."));
        assert_eq!(
            err.hint(authed).as_deref(),
            Some("Run `keenable login` to authenticate.")
        );
    }

    /// A 429 and a 402 forwarded by the daemon print the same machine
    /// error as the direct path: retry time, hint and `billing_url`.
    #[cfg(unix)]
    #[test]
    fn daemon_errors_keep_retry_time_and_billing_url() {
        let limited = ApiError {
            status: 429,
            error: "Rate limit exceeded".into(),
            retry_after: Some(622),
            request_id: Some("req-2".into()),
            ..Default::default()
        };
        let (err, authed) =
            *daemon_response_to_api_error(daemon::api_error_response(&limited, false));
        assert!(!authed);
        assert_eq!(
            err.to_machine_value(authed),
            limited.to_machine_value(false)
        );
        assert_eq!(
            err.to_machine_value(authed)["hint"],
            "Retry after 10m 22s (622s), or run `keenable login` for a higher limit."
        );
        assert_eq!(
            err.to_machine_value(authed)["billing_url"],
            crate::api::CONSOLE_URL
        );

        let out_of_credits = ApiError {
            status: 402,
            error: "Insufficient credits".into(),
            ..Default::default()
        }
        .with_v1_fields(&json!({
            "type": "billing_error",
            "code": "insufficient_credits",
            "billing_url": "https://app.keenable.ai/console/billing",
        }));
        let (err, authed) =
            *daemon_response_to_api_error(daemon::api_error_response(&out_of_credits, true));
        assert_eq!(err.exit_code(), crate::api::exit_code::OUT_OF_CREDITS);
        assert_eq!(
            err.to_machine_value(authed)["billing_url"],
            "https://app.keenable.ai/console/billing"
        );
    }

    #[test]
    fn epoch_seconds_become_rfc3339() {
        assert_eq!(
            epoch_value_to_rfc3339(&json!(1792695600)).as_deref(),
            Some("2026-10-22T19:00:00Z")
        );
        // The smallest value still read as an epoch.
        assert_eq!(
            epoch_value_to_rfc3339(&json!(100_000_000)).as_deref(),
            Some("1973-03-03T09:46:40Z")
        );
        // Leap day, and the last second of a year.
        assert_eq!(
            epoch_value_to_rfc3339(&json!(951782400)).as_deref(),
            Some("2000-02-29T00:00:00Z")
        );
        assert_eq!(
            epoch_value_to_rfc3339(&json!(1735689599)).as_deref(),
            Some("2024-12-31T23:59:59Z")
        );
    }

    #[test]
    fn epoch_milliseconds_are_detected() {
        assert_eq!(
            epoch_value_to_rfc3339(&json!(1792695600000_u64)).as_deref(),
            Some("2026-10-22T19:00:00Z")
        );
        assert_eq!(
            epoch_value_to_rfc3339(&json!(1792695600999_u64)).as_deref(),
            Some("2026-10-22T19:00:00Z")
        );
        // Milliseconds before 2001 (below the old 1e12 threshold).
        assert_eq!(
            epoch_value_to_rfc3339(&json!(946684800000_u64)).as_deref(),
            Some("2000-01-01T00:00:00Z")
        );
        assert_eq!(
            epoch_value_to_rfc3339(&json!("946684800000")).as_deref(),
            Some("2000-01-01T00:00:00Z")
        );
    }

    #[test]
    fn values_below_1e8_are_not_epochs() {
        for v in [
            json!("20261022"),
            json!("2026"),
            json!(20261022),
            json!(2026),
            json!(0),
            json!("0"),
            json!(99_999_999),
        ] {
            assert_eq!(epoch_value_to_rfc3339(&v), None, "{v}");
        }
        // Left exactly as sent, string or number, and hidden from -p.
        let mut data = json!({"published_at": "20261022", "acquired_at": 2026});
        normalize_fetch_dates(&mut data);
        assert_eq!(data["published_at"], json!("20261022"));
        assert_eq!(data["acquired_at"], json!(2026));
        assert_eq!(dates_line(&data), None);
    }

    #[test]
    fn numeric_string_and_float_epochs_convert() {
        assert_eq!(
            epoch_value_to_rfc3339(&json!("1792695600")).as_deref(),
            Some("2026-10-22T19:00:00Z")
        );
        assert_eq!(
            epoch_value_to_rfc3339(&json!(" 1792695600 ")).as_deref(),
            Some("2026-10-22T19:00:00Z")
        );
        assert_eq!(
            epoch_value_to_rfc3339(&json!(1792695600.75)).as_deref(),
            Some("2026-10-22T19:00:00Z")
        );
    }

    #[test]
    fn iso_strings_and_junk_pass_through() {
        for v in [
            json!("2026-10-22T19:00:00Z"),
            json!("2026-10-22"),
            json!(""),
            json!("yesterday"),
            json!("-5"),
            json!(-5),
            json!(true),
            json!(null),
            json!({"s": 1}),
            json!(1e20),
        ] {
            assert_eq!(epoch_value_to_rfc3339(&v), None, "{v}");
        }
    }

    #[test]
    fn normalize_fetch_dates_rewrites_only_epoch_fields() {
        let mut data = json!({
            "url": "https://example.com",
            "published_at": 1792695600,
            "acquired_at": "2026-10-23T08:00:00Z",
            "content": "1792695600",
        });
        normalize_fetch_dates(&mut data);
        assert_eq!(data["published_at"], "2026-10-22T19:00:00Z");
        assert_eq!(data["acquired_at"], "2026-10-23T08:00:00Z");
        assert_eq!(data["content"], "1792695600");
        // Absent fields stay absent rather than appearing as null.
        let mut bare = json!({"url": "https://example.com"});
        normalize_fetch_dates(&mut bare);
        assert!(bare.get("published_at").is_none());
    }

    #[test]
    fn dates_line_lists_whichever_dates_exist() {
        assert_eq!(
            dates_line(&json!({"published_at": "2026-10-22T19:00:00Z"})).as_deref(),
            Some("published: 2026-10-22T19:00:00Z")
        );
        assert_eq!(
            dates_line(&json!({"published_at": "a", "acquired_at": "b"})).as_deref(),
            Some("published: a  acquired: b")
        );
        assert_eq!(dates_line(&json!({"published_at": ""})), None);
        assert_eq!(dates_line(&json!({})), None);
    }

    const NOTE: &str = "\n\n..._This content has been truncated to stay below 50 characters_...";

    #[test]
    fn truncation_note_is_detected() {
        assert!(is_truncated(&format!("Example Domain{NOTE}")));
        // Trailing whitespace after the note doesn't hide it.
        assert!(is_truncated(&format!("Example Domain{NOTE}\n")));
        // Underscores in the page text before the note are fine.
        assert!(is_truncated(&format!("snake_case_name{NOTE}")));
        assert!(is_truncated(NOTE.trim()));
    }

    #[test]
    fn content_without_the_note_is_not_truncated() {
        assert!(!is_truncated(""));
        assert!(!is_truncated("Example Domain"));
        assert!(!is_truncated("ends with _..."));
        // The note quoted mid-page, not at the end.
        assert!(!is_truncated(&format!("{NOTE}\n\nmore text")));
        assert!(!is_truncated(
            "..._This content has been truncated_with_more_underscores_..."
        ));
        // Same opening words, but not the API's sentence.
        assert!(!is_truncated(
            "Notes\n\n..._This content has been truncated by the author_..."
        ));
        assert!(!is_truncated(
            "..._This content has been truncated to stay below many characters_..."
        ));
        assert!(!is_truncated(
            "..._This content has been truncated to stay below  characters_..."
        ));
    }

    #[test]
    fn mark_truncated_adds_flag_before_content_and_keeps_content() {
        let content = format!("Example Domain{NOTE}");
        let mut data = json!({"url": "u", "title": "t", "content": content, "author": "a"});
        mark_truncated(&mut data);
        assert_eq!(data["truncated"], json!(true));
        assert_eq!(data["content"], json!(content));
        let keys: Vec<_> = data.as_object().unwrap().keys().cloned().collect();
        assert_eq!(keys, ["url", "title", "truncated", "content", "author"]);
    }

    #[test]
    fn mark_truncated_leaves_full_content_alone() {
        let mut data = json!({"url": "u", "content": "Example Domain"});
        mark_truncated(&mut data);
        assert!(data.get("truncated").is_none());
        let mut no_content = json!({"url": "u"});
        mark_truncated(&mut no_content);
        assert!(no_content.get("truncated").is_none());
    }

    #[test]
    fn config_mode_ignores_invalid_or_missing() {
        assert_eq!(config_mode(&json!({"m": "bogus"}), "m"), None);
        assert_eq!(config_mode(&json!({}), "m"), None);
    }

    #[test]
    fn response_warning_is_surfaced_only_when_set() {
        assert_eq!(
            response_warning(
                &json!({"warning": "Some results were removed by the domain filter."})
            ),
            Some("Some results were removed by the domain filter.")
        );
        assert_eq!(response_warning(&json!({"warning": "  "})), None);
        assert_eq!(response_warning(&json!({"warning": null})), None);
        assert_eq!(response_warning(&json!({"results": []})), None);
    }

    #[test]
    fn response_warnings_lists_each_message_or_code() {
        let data = json!({"warnings": [
            {"code": "deprecated_parameter", "path": "safety_mode", "message": "Use moderation."},
            {"code": "deprecated_parameter", "path": "x", "message": "  "},
            {"path": "y"},
        ]});
        assert_eq!(
            response_warnings(&data),
            vec![
                "Use moderation.".to_string(),
                "deprecated_parameter".to_string()
            ]
        );
        assert!(response_warnings(&json!({"results": []})).is_empty());
        assert!(response_warnings(&json!({"warnings": null})).is_empty());
    }

    #[test]
    fn search_options_send_moderation_only_when_given() {
        assert!(
            SearchOptions::default()
                .to_json()
                .get("moderation")
                .is_none()
        );
        for (level, sent) in [
            (Moderation::Moderate, "moderate"),
            (Moderation::Strict, "strict"),
        ] {
            let v = SearchOptions {
                moderation: Some(level),
                ..Default::default()
            }
            .to_json();
            assert_eq!(v, json!({"moderation": sent}));
        }
    }

    #[test]
    fn build_search_body_carries_moderation_beside_the_mode() {
        let options = SearchOptions {
            moderation: Some(Moderation::Strict),
            ..Default::default()
        };
        assert_eq!(
            build_search_body("q", Some("pro"), &filters(), &options),
            json!({"query": "q", "mode": "pro", "moderation": "strict"})
        );
    }

    #[test]
    fn trim_domain_entries_leaves_absent_flags_absent() {
        assert!(trim_domain_entries(vec![]).is_empty());
        assert_eq!(trim_domain_entries(vec!["a.com".into()]), vec!["a.com"]);
    }

    #[test]
    fn trim_domain_entries_sends_blanks_beside_a_real_entry() {
        for (raw, want) in [
            (vec!["", "a.com"], vec!["", "a.com"]),
            (vec![" ", "a.com", ""], vec!["", "a.com", ""]),
            (vec!["a.com", "  "], vec!["a.com", ""]),
        ] {
            let raw: Vec<String> = raw.into_iter().map(String::from).collect();
            assert_eq!(trim_domain_entries(raw.clone()), want, "{raw:?}");
        }
    }

    #[test]
    fn build_search_body_merges_filters_with_request_fields() {
        let f = SearchFilters {
            exclude_domains: vec!["old.docs.rs".into()],
            published_after: Some("2024-01-01".into()),
            ..filters()
        };
        let options = SearchOptions {
            snippet_max_length: Some(500),
            max_results: Some(20),
            session_id: None,
            objective: None,
            moderation: None,
            client_model: Some("gpt-5.5".into()),
        };
        let body = build_search_body("rust async", Some("pro"), &f, &options);
        assert_eq!(
            body,
            json!({
                "query": "rust async",
                "mode": "pro",
                "snippet_max_length": 500,
                "max_results": 20,
                "exclude_domains": ["old.docs.rs"],
                "published_after": "2024-01-01",
            })
        );
    }

    #[test]
    fn build_search_body_sends_only_the_query_by_default() {
        let body = build_search_body("q", None, &filters(), &SearchOptions::default());
        assert_eq!(body, json!({"query": "q"}));
    }

    #[test]
    fn fold_description_keeps_top_level_fields() {
        let mut data = json!({
            "query": "q",
            "mode": "realtime",
            "warning": "Some results were removed by the domain filter.",
            "results": [{"url": "https://a.com", "description": "d"}],
        });
        fold_description_into_snippet(&mut data);
        assert_eq!(
            data,
            json!({
                "query": "q",
                "mode": "realtime",
                "warning": "Some results were removed by the domain filter.",
                "results": [{"url": "https://a.com", "snippet": "d"}],
            })
        );
    }

    #[test]
    fn key_override_takes_the_flag_then_the_env() {
        use KeyOverride::{Key, Unset};
        assert_eq!(key_override(None, None), Unset);
        assert_eq!(key_override(Some(" keen_f\n"), None), Key("keen_f".into()));
        assert_eq!(key_override(None, Some(" keen_e ")), Key("keen_e".into()));
        assert_eq!(
            key_override(Some("keen_f"), Some("keen_e")),
            Key("keen_f".into())
        );
        assert_eq!(key_override(Some("keen_f"), Some("")), Key("keen_f".into()));
    }

    #[test]
    fn a_blank_flag_is_an_error_and_never_falls_back() {
        use KeyOverride::{BlankEnv, BlankFlag};
        for blank in ["", " ", "\t\n"] {
            assert_eq!(key_override(Some(blank), None), BlankFlag, "{blank:?}");
            // Not even to a good key in the environment.
            assert_eq!(key_override(Some(blank), Some("keen_e")), BlankFlag);
            assert_eq!(key_override(None, Some(blank)), BlankEnv, "{blank:?}");
        }
    }

    #[test]
    fn a_blank_flag_error_is_a_local_error_with_a_hint() {
        let err = blank_flag_key();
        assert_eq!(err.exit_code(), 1);
        assert_eq!(
            err.display(),
            "Empty API key: --api-key was given an empty value."
        );
        assert!(err.hint(false).unwrap().contains("Remove --api-key"));
    }

    fn urls(n: usize) -> Vec<String> {
        (0..n).map(|i| format!("https://example.com/{i}")).collect()
    }

    #[test]
    fn max_age_hours_takes_minus_1_or_0_to_720_with_fractions() {
        assert_eq!(parse_max_age_hours("0"), Ok(0.0));
        assert_eq!(parse_max_age_hours("1.5"), Ok(1.5));
        assert_eq!(parse_max_age_hours("720"), Ok(720.0));
        assert_eq!(parse_max_age_hours("-1"), Ok(-1.0));
        assert_eq!(parse_max_age_hours("-1.0"), Ok(-1.0));
        for bad in [
            "-0.5", "-2", "-720", "720.5", "NaN", "-inf", "inf", "soon", "",
        ] {
            assert!(parse_max_age_hours(bad).is_err(), "{bad}");
        }
        assert!(parse_max_age_hours("-2").unwrap_err().contains("-1"));
    }

    #[test]
    fn schema_is_a_json_object_inline_or_from_a_file() {
        let inline = parse_schema(r#"{"type": "object"}"#).unwrap();
        assert_eq!(inline, json!({"type": "object"}));

        let dir = std::env::temp_dir().join(format!("keenable-schema-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("schema.json");
        std::fs::write(&file, r#"{"type": "object", "properties": {}}"#).unwrap();
        let from_file = parse_schema(&format!("@{}", file.display())).unwrap();
        assert_eq!(from_file["properties"], json!({}));
        std::fs::remove_dir_all(&dir).unwrap();

        assert!(parse_schema("[1]").unwrap_err().contains("JSON object"));
        assert!(
            parse_schema("{nope")
                .unwrap_err()
                .contains("not valid JSON")
        );
        assert!(
            parse_schema("@/no/such/schema.json")
                .unwrap_err()
                .contains("cannot read")
        );
    }

    #[test]
    fn post_body_sends_only_the_urls_by_default() {
        let body = FetchOptions::default().post_body(&urls(2));
        assert_eq!(
            body,
            json!({"urls": ["https://example.com/0", "https://example.com/1"]})
        );
    }

    #[test]
    fn post_body_maps_every_flag() {
        let options = FetchOptions {
            max_chars: Some(500),
            prompt: Some("List the plans".into()),
            max_age_hours: Some(24.0),
            schema: Some(json!({"type": "object"})),
            links: Some(10),
            images: Some(0),
            session_id: Some("sess-1".into()),
            client_model: Some("gpt-5.5".into()),
        };
        assert_eq!(
            options.post_body(&urls(1)),
            json!({
                "urls": ["https://example.com/0"],
                "content": {
                    "max_chars": 500,
                    "prompt": "List the plans",
                    "schema": {"type": "object"},
                    "links": 10,
                    "images": 0,
                },
                "retrieval": {"max_age_hours": 24},
            })
        );
        let half = FetchOptions {
            max_age_hours: Some(0.5),
            ..Default::default()
        };
        assert_eq!(half.post_body(&urls(1))["retrieval"]["max_age_hours"], 0.5);
        let stored = FetchOptions {
            max_age_hours: Some(-1.0),
            ..Default::default()
        };
        let body = stored.post_body(&urls(1));
        assert_eq!(body["retrieval"]["max_age_hours"], json!(-1));
    }

    #[test]
    fn keyed_fetch_posts_the_body_and_keeps_the_session() {
        let req = FetchOptions {
            session_id: Some("sess-1".into()),
            max_age_hours: Some(0.0),
            ..Default::default()
        }
        .keyed_request(&urls(1));
        assert_eq!(req.command, "fetch");
        assert_eq!(req.session_id.as_deref(), Some("sess-1"));
        assert_eq!(req.body.unwrap()["retrieval"]["max_age_hours"], 0);
        assert!(!req.keyless);
    }

    #[test]
    fn keyless_fetch_needs_one_url_and_free_options() {
        let plain = FetchOptions {
            max_chars: Some(10),
            prompt: Some("p".into()),
            max_age_hours: Some(0.0),
            session_id: Some("s".into()),
            ..Default::default()
        };
        assert!(plain.needs_key(&urls(1)).is_empty());
        assert_eq!(plain.needs_key(&urls(2)), ["more than one URL"]);

        for hours in [-1.0, 0.5, 24.0, 720.0] {
            let aged = FetchOptions {
                max_age_hours: Some(hours),
                ..Default::default()
            };
            assert!(aged.needs_key(&urls(1)).is_empty(), "{hours}");
        }

        let post_only = FetchOptions {
            max_age_hours: Some(1.0),
            schema: Some(json!({"type": "object"})),
            links: Some(1),
            images: Some(0),
            ..Default::default()
        };
        assert_eq!(
            post_only.needs_key(&urls(1)),
            ["--schema", "--links", "--images"]
        );
    }

    #[test]
    fn keyless_fetch_posts_one_url_with_only_the_free_options() {
        let req = FetchOptions {
            max_age_hours: Some(0.0),
            max_chars: Some(10),
            prompt: Some("p".into()),
            session_id: Some("s".into()),
            ..Default::default()
        }
        .keyless_request("https://example.com");
        assert!(req.keyless);
        assert_eq!(req.session_id.as_deref(), Some("s"));
        assert_eq!(
            req.body.unwrap(),
            json!({
                "urls": ["https://example.com"],
                "content": {"max_chars": 10, "prompt": "p"},
                "retrieval": {"max_age_hours": 0},
            })
        );
        let stored = FetchOptions {
            max_age_hours: Some(-1.0),
            ..Default::default()
        }
        .keyless_request("https://example.com");
        assert_eq!(
            stored.body.unwrap(),
            json!({"urls": ["https://example.com"], "retrieval": {"max_age_hours": -1}})
        );
        let bare = FetchOptions::default().keyless_request("https://example.com");
        assert_eq!(bare.body.unwrap(), json!({"urls": ["https://example.com"]}));
    }

    #[test]
    fn key_required_names_what_needs_a_key() {
        let err = key_required(&["more than one URL", "--schema"]);
        assert_eq!(
            err.display(),
            "API key required: Not available without a key: more than one URL, --schema."
        );
        assert!(err.hint(false).unwrap().contains("KEENABLE_API_KEY"));
    }

    #[test]
    fn a_failed_page_becomes_that_urls_error() {
        let entry = json!({"url": "https://dead.example", "error": {
            "status": 404, "error": "Not found", "message": "gone",
            "type": "target_error", "code": "page_not_found",
        }});
        assert!(is_page_error(&entry));
        let err = page_error(&entry);
        assert_eq!(err.status, 404);
        assert_eq!(err.display(), "Not found: gone");
        assert_eq!(err.code.as_deref(), Some("page_not_found"));
        assert_eq!(err.exit_code(), crate::api::exit_code::TARGET);

        let limited = page_error(&json!({"url": "u", "error": {
            "status": 429, "error": "Too many requests", "retry_after_seconds": 3,
        }}));
        assert_eq!(limited.retry_after, Some(3));
        assert_eq!(limited.exit_code(), crate::api::exit_code::RATE_LIMITED);

        assert!(!is_page_error(&json!({"url": "u", "content": "c"})));
    }

    fn failed_with(code: &str) -> ApiError {
        page_error(&json!({"url": "u", "error": {"status": 404, "error": "x", "code": code}}))
    }

    #[test]
    fn a_page_failure_names_the_feedback_command() {
        let id = Some("abc-1");
        assert_eq!(
            fetch_nudge(&failed_with("page_not_found"), id, Some(2), false).unwrap(),
            "If this page should have worked, tell Keenable: keenable feedback --fetch abc-1 --negative --result abc-1.2:- --comment \"<what you expected>\""
        );
        assert_eq!(
            fetch_nudge(&failed_with("content_not_extracted"), id, None, false).unwrap(),
            "If this page should have worked, tell Keenable: keenable feedback --fetch abc-1 --negative --comment \"<what you expected>\""
        );
        for code in FEEDBACK_NUDGE_ERRORS {
            assert!(
                fetch_nudge(&failed_with(code), id, None, false).is_some(),
                "{code}"
            );
        }
    }

    #[test]
    fn no_feedback_command_for_the_callers_own_errors_or_without_an_id() {
        for code in [
            "invalid_parameter",
            "private_url_not_allowed",
            "rate_limit_per_second",
            "insufficient_credits",
            "public_domain_requires_api_key",
            "fetcher_unavailable",
        ] {
            assert!(
                fetch_nudge(&failed_with(code), Some("abc"), None, false).is_none(),
                "{code}"
            );
        }
        assert!(fetch_nudge(&failed_with("page_not_found"), None, Some(1), false).is_none());
        let no_code = page_error(&json!({"url": "u", "error": {"status": 404, "error": "x"}}));
        assert!(fetch_nudge(&no_code, Some("abc"), None, false).is_none());
    }

    #[test]
    fn the_nudge_id_must_paste_as_is() {
        assert_eq!(
            nudge_id(&json!({"id": "fch_lamp-oak-river-mint-cove-dusk-reed-fig.2"})),
            Some("fch_lamp-oak-river-mint-cove-dusk-reed-fig.2")
        );
        for bad in [
            json!({}),
            json!({"id": ""}),
            json!({"id": "a b"}),
            json!({"id": "-x"}),
            json!({"id": "a;b"}),
            json!({"id": 7}),
        ] {
            assert_eq!(nudge_id(&bad), None, "{bad}");
        }
    }

    #[test]
    fn after_an_account_override_the_nudge_asks_to_repeat_it() {
        let fetch = fetch_nudge(&failed_with("page_not_found"), Some("f1"), None, true).unwrap();
        let search = search_nudge(&json!({"id": "s1"}), true).unwrap();
        for line in [&fetch, &search] {
            assert!(
                line.contains(
                    "tell Keenable with this call's KEENABLE_* settings: keenable feedback"
                ),
                "{line}"
            );
        }
    }

    #[test]
    fn an_empty_search_names_the_feedback_command() {
        assert_eq!(
            search_nudge(&json!({"id": "s1", "results": []}), false).unwrap(),
            "If you expected results, tell Keenable: keenable feedback --search s1 --negative --comment \"<what you expected>\""
        );
        assert!(search_nudge(&json!({"results": []}), false).is_none());
    }

    #[test]
    fn the_nudge_commands_parse() {
        use clap::Parser;
        for line in [
            fetch_nudge(&failed_with("page_not_found"), Some("f1"), Some(3), false).unwrap(),
            fetch_nudge(&failed_with("page_not_found"), Some("f1"), None, true).unwrap(),
            search_nudge(&json!({"id": "s1"}), false).unwrap(),
            search_nudge(&json!({"id": "s1"}), true).unwrap(),
        ] {
            let cmd = line.split_once(": ").unwrap().1;
            let mut args: Vec<String> = Vec::new();
            let (head, comment) = cmd.split_once(" --comment ").unwrap();
            args.extend(head.split(' ').map(str::to_string));
            args.push("--comment".into());
            args.push(comment.trim_matches('"').to_string());
            crate::Cli::try_parse_from(&args).unwrap_or_else(|e| panic!("{line}: {e}"));
        }
    }

    #[test]
    fn the_most_common_page_error_picks_the_exit_code() {
        let err = |status: u16| ApiError {
            status,
            ..Default::default()
        };
        use crate::api::exit_code::{ERROR, RATE_LIMITED, TARGET};
        assert_eq!(dominant_exit_code(&[err(404), err(429), err(404)]), TARGET);
        assert_eq!(dominant_exit_code(&[err(429), err(404)]), RATE_LIMITED);
        assert_eq!(
            dominant_exit_code(&[err(404), err(429), err(429)]),
            RATE_LIMITED
        );
        assert_eq!(dominant_exit_code(&[]), ERROR);
    }

    #[test]
    fn batch_credits_show_the_lowest_balance() {
        let pages = [
            json!({"usage": {"credits_remaining": 9}}),
            json!({"url": "u", "error": {"status": 404}}),
            json!({"usage": {"credits_remaining": 7}}),
        ];
        let data = json!({"results": pages});
        assert_eq!(
            batch_balance_line(&data, &pages).as_deref(),
            Some("Credits left: 7 (https://keenable.ai/console)")
        );
        let none = [json!({"url": "u"})];
        assert_eq!(batch_balance_line(&json!({"results": none}), &none), None);
    }

    #[test]
    fn batch_balance_reads_every_usage_shape() {
        let want = |amount: &str| Some(format!("Balance left: {amount} {CONSOLE}"));
        // A: per-page usage, numeric amounts; the lowest balance wins.
        let a = [
            json!({"usage": {"credits_remaining": 1000, "balance": {"amount": 4.0, "amount_decimal": "4", "currency": "usd"}}}),
            json!({"url": "u", "error": {"status": 404}}),
            json!({"usage": {"credits_remaining": 999, "balance": {"amount": 3.996, "amount_decimal": "3.996", "currency": "usd"}}}),
        ];
        assert_eq!(
            batch_balance_line(&json!({"results": a}), &a),
            want("$3.996")
        );
        // B: per-page usage, string amounts, compared as decimals (10 > 9.5).
        let b = [
            json!({"usage": {"credits_remaining": 2500, "balance": {"amount": "10", "currency": "usd"}}}),
            json!({"usage": {"credits_remaining": 2375, "balance": {"amount": "9.5", "currency": "usd"}}}),
        ];
        assert_eq!(batch_balance_line(&json!({"results": b}), &b), want("$9.5"));
        // C: one call-level usage, pages carry none.
        let c = [
            json!({"url": "a", "content": "x"}),
            json!({"url": "b", "content": "y"}),
        ];
        let data = json!({
            "results": c,
            "usage": {
                "items": [{"sku": "fetch", "quantity": 2, "price": {"amount": "0.001", "currency": "usd"}}],
                "total": {"amount": "0.002", "currency": "usd"},
                "balance": {"amount": "399.996", "currency": "usd"},
            },
        });
        assert_eq!(batch_balance_line(&data, &c), want("$399.996"));
        // Keyless or unbilled: no usage anywhere, no line.
        assert_eq!(batch_balance_line(&json!({"results": c}), &c), None);
        // Call-level credits never hide a page's balance or credits; they
        // are used only when no page reports either.
        let pages = [
            json!({"usage": {"credits_remaining": 50, "balance": {"amount": "3.996", "currency": "usd"}}}),
            json!({"usage": {"credits_remaining": 40}}),
        ];
        let data = json!({"results": pages, "usage": {"credits_remaining": 100}});
        assert_eq!(batch_balance_line(&data, &pages), want("$3.996"));
        let credits_only = [json!({"usage": {"credits_remaining": 40}})];
        let data = json!({"results": credits_only, "usage": {"credits_remaining": 100}});
        assert_eq!(
            batch_balance_line(&data, &credits_only),
            Some(format!("Credits left: 40 {CONSOLE}"))
        );
        let data = json!({"results": c, "usage": {"credits_remaining": 100}});
        assert_eq!(
            batch_balance_line(&data, &c),
            Some(format!("Credits left: 100 {CONSOLE}"))
        );
    }

    #[test]
    fn a_single_fetched_page_takes_the_call_usage() {
        let usage = json!({
            "items": [{"sku": "fetch", "quantity": 1, "price": {"amount": "0.001", "currency": "usd"}}],
            "total": {"amount": "0.001", "currency": "usd"},
            "balance": {"amount": "399.996", "currency": "usd"},
        });
        let page = json!({"url": "u", "content": "x"});
        let data = json!({"results": [page], "usage": usage});
        let shown = single_page_with_call_usage(data.clone()).unwrap();
        assert_eq!(shown["usage"], usage);
        assert_eq!(
            balance_line(&shown).as_deref(),
            Some("Balance left: $399.996 (https://keenable.ai/console)")
        );
        // A page's own usage (older servers) is kept as sent.
        let own = json!({"url": "u", "usage": {"credits_remaining": 3}});
        let with_own = json!({"results": [own], "usage": usage});
        assert_eq!(single_page_with_call_usage(with_own), Some(own));
        // Keyless: nothing to add.
        assert_eq!(
            single_page_with_call_usage(json!({"results": [page]})),
            Some(page)
        );
        // The call's id replaces the page's result id; without one, the page's stays.
        let numbered = json!({"url": "u", "id": "c.1"});
        let shown = single_page_with_call_usage(json!({"results": [numbered], "id": "c"}));
        assert_eq!(shown, Some(json!({"url": "u", "id": "c"})));
        assert_eq!(
            single_page_with_call_usage(json!({"results": [numbered]})),
            Some(numbered)
        );
        // A result that isn't a page object is a malformed answer, not a panic.
        for bad in [json!("invalid page"), json!(null), json!([1])] {
            let data = json!({"results": [bad], "usage": {}});
            assert_eq!(single_page_with_call_usage(data), None, "{bad}");
        }
    }

    #[test]
    fn normalize_page_cleans_a_fetched_page() {
        let mut page = json!({
            "url": "u",
            "description": "d",
            "published_at": 1792695600,
            "content": format!("x{NOTE}"),
        });
        normalize_page(&mut page);
        assert!(page.get("description").is_none());
        assert_eq!(page["published_at"], "2026-10-22T19:00:00Z");
        assert_eq!(page["truncated"], true);
    }
}
