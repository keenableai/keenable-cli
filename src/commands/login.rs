use colored::Colorize;
use reqwest::Client;
use std::io::IsTerminal;
use std::time::Duration;

use crate::api::{ApiError, api_url};
use crate::config;
use crate::constants::*;
use crate::daemon;

fn machine_name() -> String {
    std::process::Command::new("hostname")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| "unknown".to_string())
}

const DEVICE_CODE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";
const LEGACY_AGENT_CODE_GRANT: &str = "urn:ietf:params:oauth:grant-type:agent_code";
const SLOW_DOWN_STEP_SECS: u64 = 5;
const MAX_SERVER_ERROR_RETRIES: u32 = 3;
const EXPIRED_MESSAGE: &str = "Code expired. Please run `keenable login` again.";
/// `login --complete` without `--expires-at` (a device code from an older
/// `--non-interactive`) doesn't know when its code was issued, so it waits
/// at most the default code lifetime.
const COMPLETE_MAX_WAIT_SECS: u64 = DEFAULT_EXPIRES_IN;
/// `login --complete` gives up after this many polls in a row that got no
/// HTTP answer: an agent waits on the command, so a dead network must fail
/// (exit 7) instead of holding it for the code's whole lifetime.
const MAX_TRANSPORT_ERRORS: u32 = 3;
const DEFAULT_EXPIRES_IN: u64 = 600;
/// The longest any login waits for approval, whatever lifetime it is given.
const MAX_WAIT_SECS: u64 = 24 * 60 * 60;
const DEFAULT_INTERVAL: u64 = 5;

struct DeviceCode {
    device_code: String,
    user_code: String,
    verification_uri: String,
    /// The link with the code already in it (RFC 8628), when the server sends one.
    verification_uri_complete: Option<String>,
    expires_in: u64,
    interval: u64,
}

fn error_detail(body: &serde_json::Value) -> Option<String> {
    let reason = body["error_description"]
        .as_str()
        .or_else(|| body["message"].as_str());
    let fix = body["fix"].as_str();
    match (reason, fix) {
        (Some(r), Some(f)) => Some(format!("{} {}", r, f)),
        (Some(r), None) => Some(r.to_string()),
        (None, Some(f)) => Some(f.to_string()),
        (None, None) => None,
    }
}

/// The reason in a refusal sent as plain text rather than JSON: its first
/// non-empty line, at most 200 characters. An HTML page (a proxy's error
/// page) gives none.
fn plain_text_reason(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    if line.starts_with('<') {
        return None;
    }
    Some(line.chars().take(200).collect())
}

/// The first non-empty line of `input`, trimmed: the API key for
/// `login --api-key -`, or the device code for `login --complete -`.
fn read_key(input: impl std::io::BufRead) -> Result<String, &'static str> {
    for line in input.lines() {
        let line = line.map_err(|_| "Could not read the API key from stdin")?;
        let key = line.trim();
        if !key.is_empty() {
            return Ok(key.to_string());
        }
    }
    Err("No API key on stdin")
}

const BLANK_KEY: &str = "The API key is empty — nothing saved";
/// The one way to hand `login` a key: on stdin, out of the process list.
/// Printed by `stdin_key_hint` with the pipeline on a line of its own.
const STDIN_KEY_HINT: &str = "Pipe the key in:";
/// The pipeline the key hints end with. Printed with `ui::command_hint`, never
/// wrapped: a line break after `printenv` would make a pasted copy print the
/// whole environment.
const STDIN_KEY_PIPELINE: &str = "printenv KEENABLE_API_KEY | keenable login --api-key -";
/// A key as the value of `--api-key` is refused: arguments are in the process
/// list, which every user of the machine can read, and in the shell history.
const KEY_IN_ARGV: &str = "An API key given as an argument is not accepted — nothing saved. Other users of this machine can read arguments, and they stay in your shell history";
/// The same refusal for the other commands that take `--api-key`.
const TOOL_KEY_IN_ARGV: &str = "An API key given as an argument is not accepted — nothing sent. Other users of this machine can read arguments, and they stay in your shell history";
/// Where the other commands take a one-off key from instead; the pipeline
/// follows on its own line.
const ENV_KEY_HINT: &str = "Set KEENABLE_API_KEY in the environment, or save the key once with:";
/// `--api-key -` on a command other than `login`: only `login` reads stdin.
const TOOL_KEY_FROM_STDIN: &str =
    "--api-key - reads a key from stdin only for `keenable login` — nothing sent";

/// The stdin hint of `login`: the prose, then the pipeline unwrapped.
fn stdin_key_hint() {
    crate::ui::hint(STDIN_KEY_HINT);
    crate::ui::command_hint(STDIN_KEY_PIPELINE);
}

/// The hint of the other commands: `KEENABLE_API_KEY`, then the pipeline.
fn env_key_hint() {
    crate::ui::hint(ENV_KEY_HINT);
    crate::ui::command_hint(STDIN_KEY_PIPELINE);
}

/// Save the key, or stop: a blank key is refused by `config::set_api_key`
/// whatever path it came from.
fn save_key(key: &str) {
    if !config::set_api_key(key) {
        crate::ui::error(BLANK_KEY);
        stdin_key_hint();
        eprintln!();
        std::process::exit(1);
    }
}

/// An https link, or http to this machine (a local API under
/// `KEENABLE_API_URL`). Anything else is not opened.
fn is_web_link(link: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(link) else {
        return false;
    };
    match url.scheme() {
        "https" => url.host_str().is_some(),
        "http" => matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")),
        _ => false,
    }
}

/// The sign-in link to show: `verification_uri_complete` when it is a web
/// link (it already carries the code), else `verification_uri`. None when
/// neither is a web link: a link from the server is never handed on unless
/// it is a web page.
fn browser_url(code: &DeviceCode) -> Option<String> {
    code.verification_uri_complete
        .iter()
        .chain(std::iter::once(&code.verification_uri))
        .map(|link| crate::ui::one_line(link))
        .find(|link| is_web_link(link))
}

/// The command that finishes a `--non-interactive` login, as argv: which
/// login it finishes (`attempt`), the poll interval the server asked for and
/// when the code expires (Unix seconds), since `--complete` runs in another
/// process. Never the device code: it redeems the key, and arguments are in
/// the process list. `--complete` reads it from the file `login_start` saved
/// it in.
fn next_step(code: &DeviceCode, attempt: &str, now: u64) -> Vec<String> {
    vec![
        "keenable".into(),
        "login".into(),
        "--complete".into(),
        "--attempt".into(),
        attempt.into(),
        "--interval".into(),
        code.interval.to_string(),
        "--expires-at".into(),
        now.saturating_add(code.expires_in).to_string(),
    ]
}

/// A name for one `--non-interactive` login. It is not a secret and need
/// not be unguessable: it only has to differ from the login it replaces.
fn new_attempt() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    format!("{:x}{:x}", nanos, std::process::id())
}

/// What `login --non-interactive` prints: everything an agent needs to show
/// the person the link (`browser_url`, a web link) and code, and the command
/// that collects the key. `now` is the time in Unix seconds.
fn handshake_json(
    code: &DeviceCode,
    browser_url: &str,
    attempt: &str,
    now: u64,
) -> serde_json::Value {
    serde_json::json!({
        "browser_url": browser_url,
        "verification_code": code.user_code,
        "expires_in": code.expires_in,
        "interval": code.interval,
        "next_step": next_step(code, attempt, now),
    })
}

const NOT_A_WEB_LINK: &str = "The server sent a sign-in link that is not a web page; not using it";
const USE_A_KEY_HINT: &str =
    "Save a key from https://keenable.ai/console instead: keenable login --api-key -";

const LOGIN_FAILED: &str = "Login failed";

/// A failed login as an error with a message: `Login failed: <why>`.
fn login_failed(why: impl Into<String>) -> ApiError {
    ApiError {
        error: LOGIN_FAILED.into(),
        message: Some(why.into()),
        ..Default::default()
    }
}

async fn request_code(client: &Client, label: &str) -> Result<DeviceCode, Box<ApiError>> {
    let resp = client
        .post(api_url("/v1/auth/agent/code"))
        .json(&serde_json::json!({
            "client_id": CLIENT_ID,
            "label": label,
        }))
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .map_err(|e| ApiError::from_transport(&e))?;

    if !resp.status().is_success() {
        // The same error search and fetch get (the body's `error`, v1 fields,
        // retry time, request id), so `--non-interactive` exits and reports
        // like them; an OAuth `error_description` fills in the message. The
        // body's `fix` stays in `fix` only, not repeated in `message`.
        let status = resp.status();
        let (mut err, body, text) = crate::api::error_response(resp).await;
        if !body.as_ref().is_some_and(|b| b["error"].is_string()) {
            err.error = format!("HTTP {status}");
        }
        // The reason: an OAuth `error_description`, else the body's `message`
        // (already set), else a `detail` (FastAPI, RFC 7807), else the first
        // line of a body that isn't JSON.
        let field = |key: &str| {
            body.as_ref()
                .and_then(|b| b[key].as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        if let Some(desc) = field("error_description") {
            err.message = Some(desc);
        } else if err.message.as_deref().is_none_or(|m| m.trim().is_empty()) {
            err.message = match body {
                Some(_) => field("detail"),
                None => plain_text_reason(&text),
            };
        }
        return Err(Box::new(err));
    }

    let status = resp.status().as_u16();
    let error_at_status = |msg: String| ApiError {
        status,
        error: msg,
        ..Default::default()
    };
    let raw = resp
        .bytes()
        .await
        .map_err(|e| ApiError::from_transport(&e))?;
    let data: serde_json::Value = serde_json::from_slice(&raw)
        .map_err(|e| error_at_status(format!("Failed to parse code response: {}", e)))?;

    Ok(DeviceCode {
        device_code: data["device_code"]
            .as_str()
            .or_else(|| data["agent_code"].as_str())
            .ok_or_else(|| error_at_status("Missing device_code".into()))?
            .to_string(),
        user_code: data["user_code"]
            .as_str()
            .ok_or_else(|| error_at_status("Missing user_code".into()))?
            .to_string(),
        verification_uri: data["verification_uri"]
            .as_str()
            .ok_or_else(|| error_at_status("Missing verification_uri".into()))?
            .to_string(),
        verification_uri_complete: data["verification_uri_complete"]
            .as_str()
            .map(str::to_string),
        expires_in: data["expires_in"].as_u64().unwrap_or(DEFAULT_EXPIRES_IN),
        interval: data["interval"].as_u64().unwrap_or(DEFAULT_INTERVAL),
    })
}

#[derive(Debug, PartialEq)]
enum PollStep {
    Done(String),
    Wait {
        interval: u64,
        next_wait: u64,
    },
    UseLegacyGrant,
    /// The code expired (or the server never issued it).
    Expired,
    Fail(String),
}

fn grant_type_rejected(status: u16, body: &serde_json::Value) -> bool {
    if status != 400 {
        return false;
    }
    if body["error"].as_str() == Some("unsupported_grant_type")
        || body["param"].as_str() == Some("grant_type")
    {
        return true;
    }
    ["message", "error_description"].iter().any(|field| {
        body[*field]
            .as_str()
            .is_some_and(|m| m.contains("grant_type"))
    })
}

fn body_retry_after(body: &serde_json::Value) -> Option<u64> {
    body["retryAfter"]
        .as_u64()
        .or_else(|| body["retry_after_seconds"].as_u64())
}

fn unknown_error_message(error: &str, body: &serde_json::Value) -> String {
    match error_detail(body) {
        Some(detail) => format!("Authorization error: {}. {}", error, detail),
        None => format!("Authorization error: {}", error),
    }
}

fn grant_rejected_message(body: Option<&serde_json::Value>) -> String {
    let base = "Authorization error: the server rejected the login request.";
    match body.and_then(error_detail) {
        Some(detail) => format!("{} {}", base, detail),
        None => base.to_string(),
    }
}

fn server_error_failure(status: u16, body: Option<&serde_json::Value>) -> Option<String> {
    if status < 500 {
        return None;
    }
    let body = body?;
    body["error"]
        .as_str()
        .map(|error| unknown_error_message(error, body))
}

fn wait_before_poll(next_wait: u64, remaining: Duration) -> Option<Duration> {
    let wait = Duration::from_secs(next_wait);
    (wait < remaining).then_some(wait)
}

fn classify_poll(
    status: u16,
    retry_after: Option<u64>,
    body: Option<&serde_json::Value>,
    interval: u64,
) -> PollStep {
    let keep = PollStep::Wait {
        interval,
        next_wait: interval,
    };
    let retry_after = retry_after.or_else(|| body.and_then(body_retry_after));

    if status == 429 {
        let backed_off = interval.saturating_add(SLOW_DOWN_STEP_SECS);
        return PollStep::Wait {
            interval: backed_off,
            next_wait: retry_after.unwrap_or(backed_off).max(backed_off),
        };
    }

    if status >= 500 {
        return PollStep::Wait {
            interval,
            next_wait: retry_after.unwrap_or(interval).max(interval),
        };
    }

    let Some(body) = body else {
        return keep;
    };

    if (200..300).contains(&status)
        && let Some(key) = body["api_key"]
            .as_str()
            .or_else(|| body["access_token"].as_str())
    {
        // An empty key must never be saved over a working one.
        if key.trim().is_empty() {
            return PollStep::Fail("The server returned an empty API key.".to_string());
        }
        return PollStep::Done(key.to_string());
    }

    if grant_type_rejected(status, body) {
        return PollStep::UseLegacyGrant;
    }

    let server_interval = body["interval"].as_u64().unwrap_or(0);

    match body["error"].as_str() {
        Some("authorization_pending") => {
            let interval = interval.max(server_interval);
            PollStep::Wait {
                interval,
                next_wait: interval,
            }
        }
        Some("slow_down") => {
            let interval = interval
                .saturating_add(SLOW_DOWN_STEP_SECS)
                .max(server_interval);
            PollStep::Wait {
                interval,
                next_wait: interval,
            }
        }
        Some("access_denied") => PollStep::Fail("Authorization was denied.".to_string()),
        Some("expired_token") => PollStep::Expired,
        Some(e) => PollStep::Fail(unknown_error_message(e, body)),
        None => keep,
    }
}

/// How `poll_for_token` runs: for the interactive `keenable login`, or for
/// `keenable login --complete`, which an agent runs after the person
/// approved (or while they do).
#[derive(Clone, Copy, Debug, PartialEq)]
enum PollMode {
    /// With the poll interval and code lifetime the server sent.
    Interactive { interval: u64, expires_in: u64 },
    /// With the interval and expiry (Unix seconds) that `--non-interactive`
    /// put in `next_step`, when given.
    Complete {
        interval: Option<u64>,
        expires_at: Option<u64>,
    },
}

impl PollMode {
    /// The poll interval and how long to wait at most, in seconds, at `now`
    /// (Unix seconds). `--complete` without its `next_step` values uses the
    /// defaults.
    fn timing(self, now: u64) -> (u64, u64) {
        match self {
            PollMode::Interactive {
                interval,
                expires_in,
            } => (interval, expires_in),
            PollMode::Complete {
                interval,
                expires_at,
            } => (
                interval.unwrap_or(DEFAULT_INTERVAL),
                expires_at.map_or(COMPLETE_MAX_WAIT_SECS, |at| at.saturating_sub(now)),
            ),
        }
    }

    /// The first poll: the interactive flow just showed the code, so it
    /// waits one interval; `--complete` runs later and asks at once.
    fn first_wait(self, interval: u64) -> u64 {
        match self {
            PollMode::Interactive { .. } => interval,
            PollMode::Complete { .. } => 0,
        }
    }

    /// Polls in a row without an HTTP answer before giving up. The
    /// interactive flow keeps polling: the person is mid-authorization in
    /// the browser, and a dropped poll must not abort the whole flow.
    fn max_transport_errors(self) -> Option<u32> {
        match self {
            PollMode::Interactive { .. } => None,
            PollMode::Complete { .. } => Some(MAX_TRANSPORT_ERRORS),
        }
    }

    /// Whether a 5xx without a JSON `error` (a gateway's page) counts toward
    /// `MAX_SERVER_ERROR_RETRIES`: for `--complete`, so a valid code exits 9
    /// rather than waiting out its lifetime and reading as expired.
    fn counts_every_server_error(self) -> bool {
        matches!(self, PollMode::Complete { .. })
    }

    /// The message when the server says the code expired.
    fn expired_message(self) -> &'static str {
        match self {
            PollMode::Interactive { .. } => EXPIRED_MESSAGE,
            PollMode::Complete { .. } => "The device code expired, or Keenable never issued it.",
        }
    }

    /// The message when the wait ran out before the server answered.
    fn timeout_message(self) -> &'static str {
        match self {
            PollMode::Interactive { .. } => EXPIRED_MESSAGE,
            PollMode::Complete { .. } => "No approval before the device code expired.",
        }
    }
}

/// The fields of the token response that say which key was issued, for
/// `--complete`'s success JSON: never `api_key` or `access_token`.
const IDENTITY_FIELDS: [&str; 3] = ["org_id", "key_id", "label"];

/// What the token endpoint returned on approval: the key, plus the
/// non-secret `IDENTITY_FIELDS` it sent.
struct Token {
    api_key: String,
    identity: serde_json::Map<String, serde_json::Value>,
}

/// The `IDENTITY_FIELDS` the token response holds as non-blank strings,
/// with any copy of the issued `key` masked (a full key is never printed).
/// Anything else (absent, null, another type) is left out, never invented.
fn token_identity(
    body: Option<&serde_json::Value>,
    key: &str,
) -> serde_json::Map<String, serde_json::Value> {
    let scrubber = crate::commands::status::Scrubber::new(key);
    IDENTITY_FIELDS
        .iter()
        .filter_map(|field| {
            let mut value = body?.get(*field)?.as_str()?.to_string();
            scrubber.text(&mut value);
            (!value.trim().is_empty()).then(|| (field.to_string(), value.into()))
        })
        .collect()
}

/// What `login --complete` prints on success: `ok` plus the identity the
/// token response carried.
fn complete_json(identity: serde_json::Map<String, serde_json::Value>) -> serde_json::Value {
    let mut out = serde_json::Map::new();
    out.insert("ok".into(), true.into());
    out.extend(identity);
    serde_json::Value::Object(out)
}

/// Poll until the person approves and the server returns the key. A failure
/// is a `Login failed` error with the reason (plus the server's `type`,
/// `code`, `fix` and `docs_url` when it sent them), or, for `--complete`, a
/// transport error when the network stays down.
async fn poll_for_token(
    client: &Client,
    device_code: &str,
    mode: PollMode,
) -> Result<Token, Box<ApiError>> {
    let (interval, expires_in) = mode.timing(crate::update::now_epoch());
    // Capped, so an absurd lifetime (a typo'd --expires-at) can't overflow
    // the deadline.
    let deadline = std::time::Instant::now() + Duration::from_secs(expires_in.min(MAX_WAIT_SECS));
    let mut interval = interval.max(1); // a server-sent 0 must not busy-poll
    let mut next_wait = mode.first_wait(interval);
    let mut legacy = false;
    let mut server_errors = 0;
    let mut transport_errors = 0;

    let failed = |why: &str, status: u16, body: Option<&serde_json::Value>| {
        Box::new(
            ApiError {
                status,
                ..login_failed(why)
            }
            .with_v1_fields_opt(body),
        )
    };

    loop {
        // A server-sent Retry-After must not keep login waiting past the code's lifetime.
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        match wait_before_poll(next_wait, remaining) {
            Some(wait) => tokio::time::sleep(wait).await,
            None => {
                tokio::time::sleep(remaining).await;
                return Err(failed(mode.timeout_message(), 0, None));
            }
        }
        next_wait = interval;

        let payload = if legacy {
            serde_json::json!({
                "client_id": CLIENT_ID,
                "agent_code": device_code,
                "grant_type": LEGACY_AGENT_CODE_GRANT,
            })
        } else {
            serde_json::json!({
                "client_id": CLIENT_ID,
                "device_code": device_code,
                "grant_type": DEVICE_CODE_GRANT,
            })
        };

        // A poll that stalls must not run past the deadline: its timeout
        // (body included) is the time left, at most 10s.
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            return Err(failed(mode.timeout_message(), 0, None));
        }
        let sent = client
            .post(api_url("/v1/auth/agent/token"))
            .json(&payload)
            .timeout(remaining.min(Duration::from_secs(10)))
            .send()
            .await;
        // A response whose body never arrives is as much a dropped poll as
        // one that never connects.
        let answer = match sent {
            Ok(resp) => {
                let status = resp.status().as_u16();
                let retry_after = resp
                    .headers()
                    .get(reqwest::header::RETRY_AFTER)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.trim().parse::<u64>().ok());
                resp.bytes().await.map(|raw| (status, retry_after, raw))
            }
            Err(e) => Err(e),
        };
        // A dropped poll keeps polling (see `PollMode::max_transport_errors`),
        // unless the deadline cut it short: then the code has expired.
        let (status, retry_after, raw) = match answer {
            Ok(answer) => {
                transport_errors = 0;
                answer
            }
            Err(_) if std::time::Instant::now() >= deadline => {
                return Err(failed(mode.timeout_message(), 0, None));
            }
            Err(e) => {
                transport_errors += 1;
                match mode.max_transport_errors() {
                    Some(max) if transport_errors >= max => {
                        return Err(Box::new(ApiError::from_transport(&e)));
                    }
                    _ => continue,
                }
            }
        };
        let body: Option<serde_json::Value> = serde_json::from_slice(&raw).ok();

        // A backend that keeps failing must not hang login until the code
        // expires (see `PollMode::counts_every_server_error`).
        let server_error = server_error_failure(status, body.as_ref()).or_else(|| {
            (mode.counts_every_server_error() && status >= 500)
                .then(|| format!("Authorization error: HTTP {status}"))
        });
        match server_error {
            Some(message) if server_errors >= MAX_SERVER_ERROR_RETRIES => {
                return Err(failed(&message, status, body.as_ref()));
            }
            Some(_) => server_errors += 1,
            None => server_errors = 0,
        }

        match classify_poll(status, retry_after, body.as_ref(), interval) {
            PollStep::Done(key) => {
                return Ok(Token {
                    identity: token_identity(body.as_ref(), &key),
                    api_key: key,
                });
            }
            PollStep::Wait {
                interval: new_interval,
                next_wait: wait,
            } => {
                interval = new_interval.max(1);
                next_wait = wait.max(1);
            }
            // A server that predates RFC 8628 support only knows the agent_code grant.
            PollStep::UseLegacyGrant if !legacy => {
                legacy = true;
                next_wait = 0;
            }
            PollStep::UseLegacyGrant => {
                let message = grant_rejected_message(body.as_ref());
                return Err(failed(&message, status, body.as_ref()));
            }
            PollStep::Expired => {
                return Err(failed(mode.expired_message(), status, body.as_ref()));
            }
            PollStep::Fail(message) => return Err(failed(&message, status, body.as_ref())),
        }
    }
}

/// Which command the `--api-key` values belong to: `login` reads `-` from
/// stdin and names the stdin form; the other commands name `KEENABLE_API_KEY`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum KeyFlagOf {
    Login,
    Tool,
}

/// What `refuse_key_in_argv` does with one value of `--api-key`.
#[derive(Debug, PartialEq)]
pub enum KeyFlagVerdict {
    /// Blank (the command's own empty-key error), or `-` on `login`.
    Pass,
    /// A key in the arguments.
    KeyInArgv,
    /// `-` on a command other than `login`.
    StdinNotRead,
}

pub fn key_flag_verdict(value: &str, of: KeyFlagOf) -> KeyFlagVerdict {
    if value.trim().is_empty() {
        return KeyFlagVerdict::Pass;
    }
    match (value, of) {
        ("-", KeyFlagOf::Login) => KeyFlagVerdict::Pass,
        ("-", KeyFlagOf::Tool) => KeyFlagVerdict::StdinNotRead,
        _ => KeyFlagVerdict::KeyInArgv,
    }
}

/// Refuse every `--api-key` value in the arguments that is a key, or `-` on
/// a command other than `login`: exit 2 with a hint. `main` calls this right
/// after the arguments are parsed, before anything else runs, so nothing is
/// sent and the hint is never lost behind another error. It takes every
/// occurrence of the flag from argv (`main::api_key_values`), not the value
/// clap kept, so a later blank value can't hide an earlier key. The key is
/// never checked, sent, saved or printed.
pub fn refuse_key_in_argv(values: &[&str], of: KeyFlagOf) {
    let verdicts: Vec<KeyFlagVerdict> = values.iter().map(|v| key_flag_verdict(v, of)).collect();
    if verdicts.contains(&KeyFlagVerdict::KeyInArgv) {
        match of {
            KeyFlagOf::Login => {
                crate::ui::error(KEY_IN_ARGV);
                stdin_key_hint();
            }
            KeyFlagOf::Tool => {
                crate::ui::error(TOOL_KEY_IN_ARGV);
                env_key_hint();
            }
        }
    } else if verdicts.contains(&KeyFlagVerdict::StdinNotRead) {
        crate::ui::error(TOOL_KEY_FROM_STDIN);
        env_key_hint();
    } else {
        return;
    }
    eprintln!();
    std::process::exit(2);
}

pub async fn login(api_key: Option<&str>) {
    use crate::ui;

    ui::header("keenable login");

    // A bad SSL_CERT_FILE must not pass for "network error, saving anyway".
    crate::api::exit_on_bad_cert_file();
    // A config.json that can't be written must stop login here, not after
    // the server has provisioned a key that then can't be saved.
    config::ensure_config_writable();

    // `--api-key -` reads the key from stdin, keeping it out of the process
    // list and shell history.
    let from_stdin = match api_key {
        // At a terminal, ask without echoing instead of waiting silently
        // for input that would be shown on screen.
        Some("-") if std::io::stdin().is_terminal() => {
            match dialoguer::Password::new()
                .with_prompt("   API key")
                .interact()
            {
                Ok(key) if !key.trim().is_empty() => Some(key.trim().to_string()),
                _ => {
                    ui::error("No API key entered");
                    eprintln!();
                    std::process::exit(1);
                }
            }
        }
        Some("-") => match read_key(std::io::stdin().lock()) {
            Ok(key) => Some(key),
            Err(why) => {
                ui::error(why);
                stdin_key_hint();
                eprintln!();
                std::process::exit(1);
            }
        },
        // `main` has already refused a key given as the value
        // (`refuse_key_in_argv`); a blank value gets the blank-key error below.
        Some(_) | None => None,
    };
    let api_key = from_stdin.as_deref().or(api_key);

    // Fast path: --api-key provided, skip browser login
    if let Some(key) = api_key {
        // A blank key (`--api-key "$UNSET_VAR"`) stops here: no request is
        // sent, and the stored key and the daemon are left alone.
        if key.trim().is_empty() {
            ui::error(BLANK_KEY);
            stdin_key_hint();
            eprintln!();
            std::process::exit(1);
        }
        // Catch a typo'd key now rather than at first search; an unreachable
        // server must not block saving a possibly-good key.
        match crate::api::validate_api_key(key.trim()).await {
            crate::api::KeyCheck::Invalid => {
                ui::error("API key is invalid — not saved");
                ui::hint("Check the key, or run keenable login for the browser flow");
                eprintln!();
                std::process::exit(1);
            }
            crate::api::KeyCheck::Unreachable(err) => {
                ui::warning("Could not verify API key (network error) — saving anyway");
                if let Some(err) = err {
                    ui::sub_info(&err.display());
                    err.print_details();
                    eprintln!();
                }
            }
            crate::api::KeyCheck::Valid => {}
        }
        save_key(key);
        daemon::kill_daemon();
        ui::success("API key saved");
        ui::hint("You can now use: keenable search \"query\"");
        eprintln!();
        return;
    }

    let fail = |e: ApiError| -> ! {
        ui::error(&format!("Failed to start login: {}", e.display()));
        if let Some(fix) = &e.fix {
            ui::hint(&ui::printable(fix));
        }
        e.print_details();
        eprintln!();
        std::process::exit(1);
    };
    let client = crate::api::bare_client().unwrap_or_else(|e| fail(e.into()));

    // Step 1: Request device code
    let label = format!("{}-cli", machine_name());
    let code = match request_code(&client, &label).await {
        Ok(c) => c,
        Err(e) => fail(*e),
    };
    ui::step_done("Requested device code");

    // Step 2: Try to open verification link in browser. The link comes from
    // the server: only a web page is handed to the OS opener, never a file
    // or an app URL scheme.
    let link = ui::one_line(&code.verification_uri);
    if !is_web_link(&link) {
        ui::error(NOT_A_WEB_LINK);
        ui::hint(USE_A_KEY_HINT);
        eprintln!();
        std::process::exit(1);
    }
    open::that(&link).ok();
    ui::step_done("Tried opening link in browser");
    ui::sub_hint(&format!(
        "If you are an agent or on a remote machine, open {} and enter code {}",
        link.cyan(),
        ui::one_line(&code.user_code).yellow().bold()
    ));
    // Not switched on by itself: agents that run `keenable login` today and
    // wait for it must keep getting the blocking flow.
    if !std::io::stdin().is_terminal() {
        ui::sub_hint(AGENT_FLOW_HINT);
    }

    // Step 3: Poll for approval
    let step_lines = ui::step("Waiting for approval...");
    let mode = PollMode::Interactive {
        interval: code.interval,
        expires_in: code.expires_in,
    };
    let api_key = match poll_for_token(&client, &code.device_code, mode).await {
        Ok(token) => token.api_key,
        Err(e) => {
            ui::error(&ui::printable(e.message.as_deref().unwrap_or(&e.error)));
            ui::hint(
                "Run keenable login again, or save a key from https://keenable.ai/console with: keenable login --api-key -",
            );
            eprintln!();
            std::process::exit(1);
        }
    };
    ui::step_done_replace("Approved", step_lines);

    // Step 4: Save API key and restart daemon with new credentials
    save_key(&api_key);
    daemon::kill_daemon();
    ui::success("Logged in");

    ui::hint(&format!("Next: {}", "keenable configure-mcp".cyan()));
    eprintln!();
}

const AGENT_FLOW_HINT: &str = "Agents: keenable login --non-interactive (or KEENABLE_NON_INTERACTIVE=1) prints the code as JSON and exits; then run the next_step command it prints";
const NEW_CODE_HINT: &str = "Run keenable login --non-interactive for a new code, or save a key from https://keenable.ai/console with: keenable login --api-key -";
const KEY_NOT_SAVED_HINT: &str = "The key was issued but could not be saved. Fix the problem, then run keenable login --non-interactive again";
const RETRY_COMPLETE_HINT: &str = "Keenable's login service is failing; the device code is still valid until it expires. Run the same keenable login --complete again later";

/// How a failed `--complete` exits, and the hint it prints. A network error
/// or a server error that persists says nothing about the code, so it keeps
/// the CLI's exit code (7, 9) and a hint to run the same command again;
/// anything else (expired, denied, already used, invalid) needs a new code
/// and exits 1.
fn complete_failure(err: &ApiError) -> (i32, String) {
    if err.transport {
        let hint = err.transport_hint.clone().unwrap_or_else(|| {
            "Check the network, then run the same keenable login --complete again".into()
        });
        return (err.exit_code(), hint);
    }
    // By status, not `exit_code()`: a 5xx whose body carries another type
    // is still the login service failing, and the code still valid.
    if err.status >= 500 {
        return (crate::api::exit_code::SERVER, RETRY_COMPLETE_HINT.into());
    }
    (1, NEW_CODE_HINT.into())
}

/// Print one line of JSON on stdout.
fn print_json_line(value: &serde_json::Value) {
    crate::output::print_machine(value, crate::output::Output::Json);
}

/// Fail an agent-mode login: the JSON error on stdout (the keys of search's
/// YAML errors plus `hint`), a one-line `error:` summary on stderr, and exit
/// with `exit`.
fn exit_agent_error(err: &ApiError, hint: &str, exit: i32) -> ! {
    // Sent without a key, so a keyless 429 carries `billing_url` like
    // search's.
    print_json_line(&err.to_machine_value_with_hint(false, Some(hint.to_string())));
    crate::ui::error_line(&err.summary_line());
    std::process::exit(exit);
}

/// A local setup error of an agent-mode login (bad SSL_CERT_FILE, client
/// build): its transport hint, if any, and exit 1.
fn exit_agent_local_error(err: impl Into<ApiError>) -> ! {
    let err = err.into();
    let hint = err.transport_hint.clone().unwrap_or_default();
    exit_agent_error(&err, &hint, 1)
}

const CONFIG_WRITE_HINT: &str =
    "Make sure the directory of the config file is writable, then run the command again";

/// Fail an agent-mode login on a config.json that can't be changed.
fn exit_agent_config_error(err: &config::ConfigError, hint: &str) -> ! {
    exit_agent_error(&login_failed(err.message()), hint, 1)
}

/// The local checks both agent steps run before any request, reported as
/// JSON: a home directory to keep the config in, a bad SSL_CERT_FILE (not a
/// network blip), a config.json that can't be written (so no key is
/// provisioned that can't be saved). Returns the HTTP client.
fn agent_preflight() -> Client {
    if config::home_dir().is_none() {
        exit_agent_error(&login_failed(config::NO_HOME), config::NO_HOME_HINT, 1);
    }
    if let Err(e) = crate::net::check_cert_file() {
        exit_agent_local_error(e);
    }
    if let Err(e) = config::check_config_writable() {
        let hint = match e {
            config::ConfigError::Refused(..) => config::CONFIG_ERROR_HINT,
            config::ConfigError::Write(..) => CONFIG_WRITE_HINT,
        };
        exit_agent_config_error(&e, hint);
    }
    crate::api::bare_client().unwrap_or_else(|e| exit_agent_local_error(e))
}

/// `keenable login --non-interactive`: step 1 of the agent login. Requests
/// a device code, prints the link, the code and the command that finishes
/// the login as one line of JSON, and exits without waiting or opening a
/// browser.
pub async fn login_start() {
    use crate::ui;

    ui::header("keenable login");
    let client = agent_preflight();

    let label = format!("{}-cli", machine_name());
    let code = match request_code(&client, &label).await {
        Ok(c) => c,
        Err(e) => {
            let hint = e
                .transport_hint
                .clone()
                .unwrap_or_else(|| format!("Try again later. {USE_A_KEY_HINT}"));
            exit_agent_error(&e, &hint, e.exit_code());
        }
    };
    let Some(link) = browser_url(&code) else {
        exit_agent_error(&login_failed(NOT_A_WEB_LINK), USE_A_KEY_HINT, 1);
    };
    let now = crate::update::now_epoch();
    let pending = config::PendingLogin {
        attempt: new_attempt(),
        device_code: code.device_code.clone(),
        expires_at: Some(now.saturating_add(code.expires_in)),
    };
    if let Err(e) = config::save_pending_login(crate::api::api_base(), &pending) {
        exit_agent_error(
            &login_failed(format!("Could not save the device code: {e}")),
            CONFIG_WRITE_HINT,
            1,
        );
    }
    print_json_line(&handshake_json(&code, &link, &pending.attempt, now));

    ui::step_done("Requested device code");
    // Never the device code: it redeems the key once approved. It is not on
    // stdout or stderr, only in a file private to the user.
    ui::hint(&format!(
        "Open {} and enter code {}, then run the next_step command from the JSON on stdout",
        link,
        ui::one_line(&code.user_code),
    ));
    eprintln!();
}

/// `keenable login --complete`: step 2 of the agent login. Takes the device
/// code from the file step 1 saved it in (`device_code` is None), from stdin
/// (`-`) or, with a warning, from the argument. Polls until the person
/// approves (every `interval` seconds, until `expires_at`, both from
/// `next_step`; else until the saved expiry, or every 5 seconds for at most
/// 10 minutes), saves the key like the interactive flow, and prints
/// `{"ok":true}` plus the `org_id`, `key_id` and `label` the token response
/// carried.
pub async fn login_complete(
    device_code: Option<&str>,
    attempt: Option<&str>,
    interval: Option<u64>,
    expires_at: Option<u64>,
) {
    use crate::ui;

    ui::header("keenable login");
    const CODE_HINT: &str = "Run the next_step that keenable login --non-interactive printed, or pipe the device code in with --complete -";
    const NO_PENDING_HINT: &str =
        "Run keenable login --non-interactive first, then the next_step it prints";
    const REPLACED_HINT: &str = "Run the next_step that the newest keenable login --non-interactive printed. The person must approve the link of that one";
    const UNREADABLE_HINT: &str = "Make the file readable and run the same command again, or delete it and run keenable login --non-interactive for a new code";
    const ATTEMPT_HINT: &str = "Run next_step as keenable login --non-interactive prints it, or pipe a device code in with --complete - and no --attempt";
    const WAIT_ENDED_HINT: &str =
        "Run the next_step that keenable login --non-interactive printed again";
    const CODE_IN_ARGV: &str = "The device code is on the command line, where other users of this machine can read it. Run next_step as keenable login --non-interactive prints it, or pipe the code in with --complete -";
    // `--attempt` names the saved login. With a code from the caller there
    // is nothing to check it against, and the login it names may be another.
    if device_code.is_some() && attempt.is_some() {
        if device_code != Some("-") {
            ui::warning(CODE_IN_ARGV);
        }
        exit_agent_error(
            &login_failed("--attempt cannot be used with a device code"),
            ATTEMPT_HINT,
            1,
        );
    }
    let client = agent_preflight();

    let (device_code, saved_expiry, in_argv) = match device_code {
        None => match config::pending_login(crate::api::api_base()) {
            // `next_step` names its login: when a newer --non-interactive
            // replaced it, the saved code is that one's, approved through
            // another link than the one this agent showed.
            Ok(Some(pending)) if attempt.is_some_and(|named| named != pending.attempt) => {
                exit_agent_error(
                    &login_failed("A newer keenable login --non-interactive replaced this login"),
                    REPLACED_HINT,
                    1,
                )
            }
            Ok(Some(pending)) => (pending.device_code, pending.expires_at, false),
            Ok(None) => exit_agent_error(
                &login_failed("No login is waiting to be completed"),
                NO_PENDING_HINT,
                1,
            ),
            Err(why) => exit_agent_error(&login_failed(why), UNREADABLE_HINT, 1),
        },
        // `-` reads the code from stdin, out of the process list (like
        // `--api-key -`). It never waits for typing.
        Some("-") => {
            let code = (!std::io::stdin().is_terminal())
                .then(|| read_key(std::io::stdin().lock()).ok())
                .flatten();
            let code = code.unwrap_or_else(|| {
                exit_agent_error(&login_failed("No device code on stdin"), CODE_HINT, 1)
            });
            (code, None, false)
        }
        Some(code) => (code.trim().to_string(), None, true),
    };
    if device_code.is_empty() {
        exit_agent_error(&login_failed("The device code is empty"), CODE_HINT, 1);
    }
    if in_argv {
        ui::warning(CODE_IN_ARGV);
    }
    // Forgets the saved login only while it still holds this code.
    let forget_saved_code = || {
        if let Err(e) = config::clear_pending_login_of(crate::api::api_base(), &device_code) {
            ui::warning(&format!(
                "Could not remove {}: {e}. Delete the file",
                config::pending_login_file_shown()
            ));
        }
    };

    let step_lines = ui::step("Waiting for approval...");
    let mode = PollMode::Complete {
        interval,
        expires_at: expires_at.or(saved_expiry),
    };
    let token = match poll_for_token(&client, &device_code, mode).await {
        Ok(token) => token,
        Err(e) => {
            let (exit, hint) = complete_failure(&e);
            // The saved code is kept unless it is dead: the server refused
            // it, or its own expiry passed. A wait cut short by a caller's
            // --expires-at (no answer, status 0) says nothing about the
            // code, and nor does a network or server error (exit 7, 9).
            let refused = exit == 1 && e.status != 0;
            let expired = saved_expiry.is_some_and(|at| at <= crate::update::now_epoch());
            if refused || expired {
                forget_saved_code();
            }
            // The caller's own deadline ended the wait: the saved code is
            // kept, so the answer must not send the agent for a new one. It
            // claims nothing about the code: an answer may have been cut off.
            if exit == 1 && !refused && !expired && saved_expiry.is_some() {
                exit_agent_error(
                    &login_failed("The wait ended before a complete answer arrived"),
                    WAIT_ENDED_HINT,
                    1,
                );
            }
            exit_agent_error(&e, &hint, exit);
        }
    };
    forget_saved_code();
    ui::step_done_replace("Approved", step_lines);

    // Saved and the daemon restarted as the interactive flow does, but a
    // failure is reported as JSON too. The code is spent by now.
    match config::try_set_api_key(&token.api_key) {
        Ok(true) => {}
        Ok(false) => exit_agent_error(&login_failed(BLANK_KEY), NEW_CODE_HINT, 1),
        Err(e) => exit_agent_config_error(&e, KEY_NOT_SAVED_HINT),
    }
    daemon::kill_daemon();
    print_json_line(&complete_json(token.identity));
    ui::success("Logged in");
    ui::hint(&format!("Next: {}", "keenable configure-mcp --all".cyan()));
    eprintln!();
}

pub fn logout() {
    use crate::ui;

    ui::header("keenable logout");

    // Stop the daemon first: it holds the key in memory, and must not keep
    // serving with it if the config can't be updated below.
    daemon::kill_daemon();
    config::ensure_config_writable();
    config::clear_credentials();
    // A login that waits for approval would still provision a key.
    let pending_left = config::clear_pending_login().err();
    let kept = config::remove_api_key();
    // A command run between the first stop and the removal may have started
    // a daemon that loaded the old key; stop it too. Any daemon started from
    // here on reads the config without the key.
    daemon::kill_daemon();

    ui::step_done("Cleared credentials");
    ui::step_done("Removed API key");
    ui::success("Logged out");
    if !kept.is_empty() {
        ui::info(&format!(
            "Keys saved for other API addresses were kept: {}. Run keenable logout with KEENABLE_API_URL set to remove one.",
            kept.join(", ")
        ));
    }
    // configure-mcp copied the key into these clients' own config files;
    // logging out of the CLI does not reach them.
    let holding = crate::commands::mcp_common::clients_holding_api_key();
    if !holding.is_empty() {
        ui::warning(&format!(
            "An API key is still stored in the MCP config of: {}",
            holding.join(", ")
        ));
        ui::hint(&format!(
            "Remove it there too with: {}",
            "keenable reset --all".cyan()
        ));
    }
    if let Some(e) = pending_left {
        ui::warning(&format!(
            "Could not remove {}: {e}. A login that waits for approval can still be completed: delete the file",
            config::pending_login_file_shown()
        ));
        eprintln!();
        std::process::exit(1);
    }
    eprintln!();
}

#[cfg(test)]
mod tests {
    #[test]
    fn plain_text_reason_takes_the_first_line_and_skips_html() {
        assert_eq!(
            plain_text_reason("\n  Blocked here. \nmore").as_deref(),
            Some("Blocked here.")
        );
        assert_eq!(plain_text_reason("<html><body>502</body></html>"), None);
        assert_eq!(plain_text_reason("  \n"), None);
        assert_eq!(
            plain_text_reason(&"x".repeat(500)).map(|s| s.len()),
            Some(200)
        );
    }

    use super::*;

    #[test]
    fn read_key_takes_the_first_non_empty_line() {
        assert_eq!(
            read_key(&b"\n  keen_abc \r\nignored\n"[..]),
            Ok("keen_abc".into())
        );
        assert_eq!(read_key(&b"keen_abc"[..]), Ok("keen_abc".into()));
        assert_eq!(read_key(&b""[..]), Err("No API key on stdin"));
        assert_eq!(read_key(&b" \n\n"[..]), Err("No API key on stdin"));
    }

    #[test]
    fn only_web_links_are_opened() {
        for ok in [
            "https://keenable.ai/link?code=ABCD",
            "http://localhost:3000/link",
            "http://127.0.0.1:3000/link",
            "http://[::1]:3000/link",
        ] {
            assert!(is_web_link(ok), "{ok}");
        }
        for bad in [
            "file:///etc/passwd",
            "http://keenable.ai/link",
            "ms-msdt:/id",
            "javascript:alert(1)",
            "keenable.ai/link",
            "",
        ] {
            assert!(!is_web_link(bad), "{bad}");
        }
    }
    use serde_json::json;

    fn device_code(uri: &str, complete: Option<&str>) -> DeviceCode {
        DeviceCode {
            device_code: "dev_123".into(),
            user_code: "ABCD-EFGH".into(),
            verification_uri: uri.into(),
            verification_uri_complete: complete.map(String::from),
            expires_in: 600,
            interval: 5,
        }
    }

    #[test]
    fn next_step_carries_the_interval_and_expiry_and_never_the_device_code() {
        // Arguments are in the process list, which every user of the machine
        // can read, and the device code redeems the key.
        let mut code = device_code("https://app.keenable.ai/link", None);
        code.interval = 30;
        assert_eq!(
            next_step(&code, "a1", 1_000),
            [
                "keenable",
                "login",
                "--complete",
                "--attempt",
                "a1",
                "--interval",
                "30",
                "--expires-at",
                "1600"
            ]
        );
    }

    #[test]
    fn next_step_parses_as_the_complete_command() {
        use clap::Parser;
        let code = device_code("https://app.keenable.ai/link", None);
        let cli = crate::Cli::try_parse_from(next_step(&code, "a1", 1_000)).unwrap();
        match cli.command {
            crate::Commands::Login {
                complete,
                attempt,
                interval,
                expires_at,
                ..
            } => {
                // No value: the code comes from the file step 1 saved.
                assert_eq!(complete, Some(None));
                assert_eq!(attempt.as_deref(), Some("a1"));
                assert_eq!(interval, Some(5));
                assert_eq!(expires_at, Some(1600));
            }
            _ => panic!("not login"),
        }
    }

    #[test]
    fn complete_still_takes_a_code_or_a_dash() {
        use clap::Parser;
        for (args, want) in [
            (&["keenable", "login", "--complete", "-"][..], "-"),
            (&["keenable", "login", "--complete", "dev_123"], "dev_123"),
            // A code that starts with a hyphen needs the `=` form.
            (&["keenable", "login", "--complete=-abc123"], "-abc123"),
        ] {
            match crate::Cli::try_parse_from(args).unwrap().command {
                crate::Commands::Login { complete, .. } => {
                    assert_eq!(complete, Some(Some(want.to_string())), "{args:?}");
                }
                _ => panic!("not login"),
            }
        }
    }

    #[test]
    fn handshake_has_the_link_code_timing_and_next_step() {
        let code = device_code(
            "https://app.keenable.ai/link",
            Some("https://app.keenable.ai/link?code=ABCD-EFGH"),
        );
        let v = handshake_json(&code, &browser_url(&code).unwrap(), "a1", 1_000);
        assert_eq!(
            v.to_string(),
            r#"{"browser_url":"https://app.keenable.ai/link?code=ABCD-EFGH","verification_code":"ABCD-EFGH","expires_in":600,"interval":5,"next_step":["keenable","login","--complete","--attempt","a1","--interval","5","--expires-at","1600"]}"#
        );
    }

    #[test]
    fn handshake_falls_back_to_verification_uri() {
        let link = "https://app.keenable.ai/link";
        for complete in [
            None,
            Some("file:///etc/passwd"),
            Some("http://keenable.ai/x"),
        ] {
            assert_eq!(
                browser_url(&device_code(link, complete)).as_deref(),
                Some(link),
                "{complete:?}"
            );
        }
        let local = "http://127.0.0.1:3000/link";
        assert_eq!(
            browser_url(&device_code(local, None)).as_deref(),
            Some(local)
        );
    }

    #[test]
    fn handshake_refuses_a_link_that_is_not_a_web_page() {
        for (uri, complete) in [
            ("http://app.keenable.ai/link", None),
            ("file:///etc/passwd", None),
            ("javascript:alert(1)", Some("ms-msdt:/id")),
            (
                "http://app.keenable.ai/link",
                Some("http://app.keenable.ai/link?code=X"),
            ),
        ] {
            assert_eq!(browser_url(&device_code(uri, complete)), None, "{uri}");
        }
    }

    #[test]
    fn browser_url_drops_control_characters() {
        let code = device_code("https://app.keenable.ai/link\u{1b}]0;x\u{7}", None);
        let link = browser_url(&code).unwrap();
        assert!(!link.chars().any(char::is_control), "{link:?}");
    }

    #[test]
    fn agent_errors_use_the_yaml_error_keys_plus_hint() {
        let err = login_failed("Authorization was denied.").with_v1_fields(&json!({
            "code": "device_code_denied",
            "type": "invalid_request_error",
        }));
        assert_eq!(
            err.to_machine_value_with_hint(false, Some("Run it again".into()))
                .to_string(),
            r#"{"error":"Login failed","type":"invalid_request_error","code":"device_code_denied","message":"Authorization was denied.","hint":"Run it again"}"#
        );
        // A keyless 429 adds billing_url after hint, as search's errors do.
        let limited = ApiError {
            status: 429,
            error: "Too many requests".into(),
            ..Default::default()
        }
        .with_v1_fields(
            &json!({"type": "rate_limit_error", "billing_url": "https://keenable.ai/b"}),
        );
        let v = limited.to_machine_value_with_hint(false, Some("Later".into()));
        let keys: Vec<&String> = v.as_object().unwrap().keys().collect();
        assert_eq!(
            keys.iter()
                .rev()
                .take(2)
                .map(|k| k.as_str())
                .collect::<Vec<_>>(),
            ["status", "billing_url"],
            "{v}"
        );
        assert_eq!(v["hint"], "Later");
    }

    #[test]
    fn backoff_never_overflows() {
        let max = u64::MAX;
        assert_eq!(classify_poll(429, None, None, max), wait(max, max));
        assert_eq!(
            classify_poll(400, None, Some(&json!({"error": "slow_down"})), max),
            wait(max, max)
        );
    }

    #[test]
    fn complete_prints_the_identity_but_never_the_key() {
        let body = json!({
            "api_key": "keen_secret",
            "access_token": "keen_secret",
            "token_type": "Bearer",
            "key_id": "key_1",
            "org_id": "org_1",
            "label": "agent on build-01",
        });
        assert_eq!(
            complete_json(token_identity(Some(&body), "keen_secret")).to_string(),
            r#"{"ok":true,"org_id":"org_1","key_id":"key_1","label":"agent on build-01"}"#
        );
        // Unknown, null, blank or non-string fields are left out.
        let sparse = json!({"api_key": "keen_x", "org_id": null, "key_id": 7, "label": " "});
        assert_eq!(
            complete_json(token_identity(Some(&sparse), "keen_x")),
            json!({"ok": true})
        );
        assert_eq!(
            complete_json(token_identity(None, "keen_x")),
            json!({"ok": true})
        );
        // A server that echoes the key in an identity field: masked.
        let key = "keen_abcdefghijklmnopwxyz";
        let echo = json!({"api_key": key, "key_id": key, "label": format!("cli {key}")});
        let out = complete_json(token_identity(Some(&echo), key)).to_string();
        assert!(!out.contains(key), "{out}");
        assert!(out.contains("keen_…wxyz"), "{out}");
    }

    #[test]
    fn complete_keeps_a_valid_code_on_network_and_server_errors() {
        // A server error that persists: exit 9, run the same command again.
        let unavailable = ApiError {
            status: 503,
            ..login_failed("Authorization error: Service unavailable")
        }
        .with_v1_fields(&json!({"type": "api_error", "code": "device_login_unavailable"}));
        let (exit, hint) = complete_failure(&unavailable);
        assert_eq!(exit, 9);
        assert!(hint.contains("same keenable login --complete"), "{hint}");
        assert!(!hint.contains("--non-interactive"), "{hint}");
        // An older server without a v1 type: still 9 from the status.
        let untyped = ApiError {
            status: 500,
            ..login_failed("Authorization error: Internal server error")
        };
        assert_eq!(complete_failure(&untyped).0, 9);
        // A 5xx whose body carries a type that maps elsewhere: still 9.
        for kind in ["rate_limit_error", "authentication_error"] {
            let odd = ApiError {
                status: 503,
                ..login_failed("Authorization error: HTTP 503")
            }
            .with_v1_fields(&json!({"type": kind}));
            assert_eq!(complete_failure(&odd).0, 9, "{kind}");
        }
        // An expired, denied or used code needs a new one.
        let expired = ApiError {
            status: 400,
            ..login_failed("The device code expired, or Keenable never issued it.")
        };
        assert_eq!(complete_failure(&expired), (1, NEW_CODE_HINT.to_string()));
        // The wait ran out: no status, not a transport error.
        assert_eq!(complete_failure(&login_failed("timeout")).0, 1);
    }

    #[test]
    fn complete_asks_at_once_and_stops_on_a_dead_network() {
        let interactive = PollMode::Interactive {
            interval: 5,
            expires_in: 600,
        };
        let complete = PollMode::Complete {
            interval: None,
            expires_at: None,
        };
        assert_eq!(interactive.timing(1_000), (5, 600));
        // Without next_step's values: the defaults.
        assert_eq!(
            complete.timing(1_000),
            (DEFAULT_INTERVAL, DEFAULT_EXPIRES_IN)
        );
        // With them: the server's interval, and the time the code has left.
        let carried = PollMode::Complete {
            interval: Some(30),
            expires_at: Some(2_800),
        };
        assert_eq!(carried.timing(1_000), (30, 1_800));
        assert_eq!(carried.timing(3_000), (30, 0));
        assert_eq!(interactive.first_wait(5), 5);
        assert_eq!(complete.first_wait(5), 0);
        assert_eq!(interactive.max_transport_errors(), None);
        assert_eq!(complete.max_transport_errors(), Some(MAX_TRANSPORT_ERRORS));
        // The interactive flow keeps its messages.
        assert_eq!(interactive.expired_message(), EXPIRED_MESSAGE);
        assert_eq!(interactive.timeout_message(), EXPIRED_MESSAGE);
    }

    fn wait(interval: u64, next_wait: u64) -> PollStep {
        PollStep::Wait {
            interval,
            next_wait,
        }
    }

    #[test]
    fn rfc_pending_is_400_and_keeps_polling() {
        let body = json!({"error": "authorization_pending", "interval": 5});
        assert_eq!(classify_poll(400, None, Some(&body), 5), wait(5, 5));
    }

    #[test]
    fn legacy_pending_is_200_and_keeps_polling() {
        let body = json!({"error": "authorization_pending"});
        assert_eq!(classify_poll(200, None, Some(&body), 5), wait(5, 5));
    }

    #[test]
    fn slow_down_adds_five_seconds_or_takes_the_server_interval() {
        let body = json!({"error": "slow_down"});
        assert_eq!(classify_poll(400, None, Some(&body), 5), wait(10, 10));
        let body = json!({"error": "slow_down", "interval": 20});
        assert_eq!(classify_poll(400, None, Some(&body), 5), wait(20, 20));
    }

    #[test]
    fn rate_limit_backs_off_and_respects_retry_after() {
        let body = json!({"error": "Too many requests. Please try again later.", "retryAfter": 30});
        assert_eq!(classify_poll(429, Some(30), Some(&body), 5), wait(10, 30));
        let no_hint = json!({"error": "Too many requests. Please try again later."});
        assert_eq!(classify_poll(429, None, Some(&no_hint), 5), wait(10, 10));
        assert_eq!(classify_poll(429, Some(2), None, 5), wait(10, 10));
    }

    #[test]
    fn server_errors_wait_for_retry_after_and_keep_polling() {
        let body = json!({"error": "temporarily_unavailable", "retry_after_seconds": 3});
        assert_eq!(classify_poll(503, Some(3), Some(&body), 5), wait(5, 5));
        assert_eq!(classify_poll(503, Some(12), Some(&body), 5), wait(5, 12));
    }

    #[test]
    fn success_returns_the_key_from_either_shape() {
        assert_eq!(
            classify_poll(200, None, Some(&json!({"api_key": "keen_a"})), 5),
            PollStep::Done("keen_a".into())
        );
        assert_eq!(
            classify_poll(
                200,
                None,
                Some(&json!({"access_token": "keen_b", "token_type": "Bearer"})),
                5
            ),
            PollStep::Done("keen_b".into())
        );
    }

    #[test]
    fn terminal_errors_fail_on_both_status_codes() {
        for status in [200, 400] {
            assert_eq!(
                classify_poll(status, None, Some(&json!({"error": "expired_token"})), 5),
                PollStep::Expired
            );
            assert_eq!(
                classify_poll(status, None, Some(&json!({"error": "access_denied"})), 5),
                PollStep::Fail("Authorization was denied.".into())
            );
        }
    }

    #[test]
    fn unknown_errors_show_the_server_reason_and_fix() {
        let body = json!({
            "error": "invalid_grant",
            "error_description": "This device_code was issued to a different client_id.",
            "fix": "Poll with the same client_id."
        });
        assert_eq!(
            classify_poll(400, None, Some(&body), 5),
            PollStep::Fail(
                "Authorization error: invalid_grant. This device_code was issued to a different client_id. Poll with the same client_id.".into()
            )
        );
    }

    #[test]
    fn an_older_server_rejecting_the_standard_grant_switches_to_legacy() {
        let body = json!({
            "error": "Invalid parameter",
            "message": "\"grant_type\" must be \"urn:ietf:params:oauth:grant-type:agent_code\""
        });
        assert_eq!(
            classify_poll(400, None, Some(&body), 5),
            PollStep::UseLegacyGrant
        );
    }

    #[test]
    fn body_retry_after_is_used_when_the_header_is_missing() {
        let body = json!({"error": "Too many requests. Please try again later.", "retryAfter": 30});
        assert_eq!(classify_poll(429, None, Some(&body), 5), wait(10, 30));
        let body = json!({"error": "temporarily_unavailable", "retry_after_seconds": 12});
        assert_eq!(classify_poll(503, None, Some(&body), 5), wait(5, 12));
        let body = json!({"error": "x", "retryAfter": 60});
        assert_eq!(classify_poll(429, Some(20), Some(&body), 5), wait(10, 20));
    }

    #[test]
    fn unknown_errors_without_detail_keep_the_old_message() {
        assert_eq!(
            classify_poll(404, None, Some(&json!({"error": "Not found"})), 5),
            PollStep::Fail("Authorization error: Not found".into())
        );
    }

    #[test]
    fn grant_rejection_is_detected_across_error_shapes() {
        let current = json!({
            "error": "Invalid parameter",
            "message": "\"grant_type\": must be \"urn:ietf:params:oauth:grant-type:agent_code\""
        });
        let with_code = json!({
            "error": "Invalid parameter",
            "code": "invalid_parameter",
            "param": "grant_type",
            "message": "\"grant_type\": must be \"urn:ietf:params:oauth:grant-type:agent_code\""
        });
        let rfc = json!({"error": "unsupported_grant_type"});
        for body in [current, with_code, rfc] {
            assert_eq!(
                classify_poll(400, None, Some(&body), 5),
                PollStep::UseLegacyGrant
            );
        }
        let missing_code = json!({
            "error": "invalid_request",
            "code": "missing_parameter",
            "param": "device_code"
        });
        assert_ne!(
            classify_poll(400, None, Some(&missing_code), 5),
            PollStep::UseLegacyGrant
        );
        let rejected = json!({"error": "Invalid parameter", "message": "\"grant_type\": bad"});
        assert_ne!(
            classify_poll(429, None, Some(&rejected), 5),
            PollStep::UseLegacyGrant
        );
    }

    #[test]
    fn waits_never_outlive_the_code() {
        assert_eq!(
            wait_before_poll(5, Duration::from_secs(600)),
            Some(Duration::from_secs(5))
        );
        assert_eq!(wait_before_poll(3600, Duration::from_secs(30)), None);
        assert_eq!(wait_before_poll(30, Duration::from_secs(30)), None);
        assert_eq!(wait_before_poll(0, Duration::ZERO), None);
        assert_eq!(
            wait_before_poll(0, Duration::from_secs(1)),
            Some(Duration::ZERO)
        );
    }

    #[test]
    fn persistent_server_errors_fail_with_the_old_message() {
        assert_eq!(
            server_error_failure(500, Some(&json!({"error": "Internal server error"}))),
            Some("Authorization error: Internal server error".to_string())
        );
        let body = json!({
            "error": "temporarily_unavailable",
            "error_description": "Try again shortly.",
            "retry_after_seconds": 3
        });
        assert_eq!(
            server_error_failure(503, Some(&body)),
            Some("Authorization error: temporarily_unavailable. Try again shortly.".to_string())
        );
        assert_eq!(server_error_failure(502, None), None);
        assert_eq!(
            server_error_failure(502, Some(&json!({"message": "x"}))),
            None
        );
        assert_eq!(
            server_error_failure(429, Some(&json!({"error": "Too many requests"}))),
            None
        );
        assert_eq!(
            server_error_failure(400, Some(&json!({"error": "authorization_pending"}))),
            None
        );
    }

    #[test]
    fn a_second_grant_rejection_keeps_the_server_reason() {
        let base = "Authorization error: the server rejected the login request.";
        assert_eq!(grant_rejected_message(None), base);
        assert_eq!(grant_rejected_message(Some(&json!({"error": "x"}))), base);
        let body =
            json!({"error": "Invalid parameter", "message": "\"grant_type\": must be agent_code"});
        assert_eq!(
            grant_rejected_message(Some(&body)),
            format!("{} \"grant_type\": must be agent_code", base)
        );
    }

    #[test]
    fn unparseable_bodies_keep_polling() {
        assert_eq!(classify_poll(200, None, None, 5), wait(5, 5));
        assert_eq!(classify_poll(502, None, None, 5), wait(5, 5));
    }

    #[test]
    fn an_empty_key_from_the_server_fails_instead_of_being_saved() {
        for body in [
            json!({"api_key": ""}),
            json!({"api_key": "  "}),
            json!({"access_token": "\n"}),
        ] {
            assert_eq!(
                classify_poll(200, None, Some(&body), 5),
                PollStep::Fail("The server returned an empty API key.".into()),
                "{body}"
            );
        }
    }
}
