//! `keenable status` end to end: the built binary against a loopback stub
//! API whose answers each test picks. No request leaves the machine.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

/// One request the stub received: method, path and `X-API-Key`.
#[derive(Clone, Debug)]
struct Seen {
    method: String,
    path: String,
    api_key: Option<String>,
}

type Log = Arc<Mutex<Vec<Seen>>>;
/// Path → (status, JSON body). Any other path is a 404.
type Routes = Arc<HashMap<&'static str, (u16, String)>>;

const KEY: &str = "keen_test_0123456789abcdefwxyz";
const MASKED: &str = "keen_…wxyz";

fn user_body() -> String {
    json!({
        "user_id": "usr_123",
        "email": "dev@example.com",
        "display_name": "Ada Lovelace",
        "org_id": "org_456",
        "org_name": "Example Inc"
    })
    .to_string()
}

fn billing_body() -> String {
    json!({
        "object": "billing",
        "prices": [],
        "account": {
            "balance": {"available": {"amount": 12.34, "amount_decimal": "12.34", "currency": "usd"}},
            "billing_url": "https://keenable.ai/console/billing",
            "as_of": "2026-11-28T12:00:00Z"
        }
    })
    .to_string()
}

async fn spawn_stub(routes: Vec<(&'static str, u16, String)>) -> (u16, Log) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let routes: Routes = Arc::new(
        routes
            .into_iter()
            .map(|(path, status, body)| (path, (status, body)))
            .collect(),
    );
    let log = Log::default();
    let seen = log.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (seen, routes) = (seen.clone(), routes.clone());
            tokio::spawn(async move {
                let _ = serve(stream, seen, routes).await;
            });
        }
    });
    (port, log)
}

async fn serve(stream: TcpStream, seen: Log, routes: Routes) -> std::io::Result<()> {
    let mut stream = BufReader::new(stream);
    let mut line = String::new();
    stream.read_line(&mut line).await?;
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let path = parts.next().unwrap_or_default().to_string();
    let (mut content_length, mut api_key) = (0usize, None);
    loop {
        line.clear();
        if stream.read_line(&mut line).await? == 0 || line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                content_length = value.trim().parse().unwrap_or(0);
            } else if name.eq_ignore_ascii_case("x-api-key") {
                api_key = Some(value.trim().to_string());
            }
        }
    }
    let mut body = vec![0; content_length];
    stream.read_exact(&mut body).await?;
    let (status, payload) = routes
        .get(path.as_str())
        .cloned()
        .unwrap_or((404, r#"{"error":"Not found"}"#.into()));
    seen.lock().unwrap().push(Seen {
        method,
        path,
        api_key,
    });
    let response = format!(
        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\nx-request-id: req_stub\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{payload}",
        payload.len(),
    );
    stream.get_mut().write_all(response.as_bytes()).await?;
    stream.get_mut().shutdown().await
}

/// A fresh `KEENABLE_HOME` with a fresh update-check cache, so the human
/// output never waits on GitHub.
fn temp_home(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "kn-status-{name}-{}-{}",
        std::process::id(),
        nanos % 1_000_000_000
    ));
    std::fs::create_dir_all(dir.join(".keenable")).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    std::fs::write(
        dir.join(".keenable/.update_check"),
        format!(r#"{{"last_check":{now},"latest_version":"0.0.0"}}"#),
    )
    .unwrap();
    dir
}

fn write_config(home: &Path, config: &Value) {
    std::fs::write(home.join(".keenable/config.json"), config.to_string()).unwrap();
}

/// Run the binary with `KEENABLE_API_URL` set and `KEENABLE_API_KEY` set to
/// `key_env` (or unset).
async fn keenable(home: &Path, api_url: &str, args: &[&str], key_env: Option<&str>) -> Output {
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_keenable"));
    cmd.args(args)
        .env("KEENABLE_HOME", home)
        .env("KEENABLE_API_URL", api_url)
        .env("KEENABLE_APP_TITLE", "keenable-cli-test")
        .env("NO_COLOR", "1")
        .stdin(std::process::Stdio::null());
    match key_env {
        Some(key) => cmd.env("KEENABLE_API_KEY", key),
        None => cmd.env_remove("KEENABLE_API_KEY"),
    };
    for var in [
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "all_proxy",
    ] {
        cmd.env_remove(var);
    }
    tokio::time::timeout(std::time::Duration::from_secs(60), cmd.output())
        .await
        .expect("keenable timed out")
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// stdout of a `--json` run: one line holding a JSON object.
fn json_out(out: &Output) -> Value {
    let stdout = text(&out.stdout);
    assert!(
        stdout.ends_with('\n') && stdout.matches('\n').count() == 1,
        "--json is one line: {stdout:?}"
    );
    serde_json::from_str(&stdout).unwrap()
}

/// The full key is never printed, on either stream.
fn assert_key_hidden(out: &Output) {
    for stream in [&out.stdout, &out.stderr] {
        assert!(!text(stream).contains(KEY), "{}", text(stream));
    }
}

fn ok_routes() -> Vec<(&'static str, u16, String)> {
    vec![
        ("/v1/auth/user", 200, user_body()),
        ("/v1/billing", 200, billing_body()),
    ]
}

#[tokio::test]
async fn json_reports_identity_balance_and_key_source() {
    let (port, log) = spawn_stub(ok_routes()).await;
    let base = format!("http://127.0.0.1:{port}");
    let home = temp_home("ok");
    write_config(
        &home,
        &json!({"api_keys": {&base: KEY}, "default_search_mode": "realtime"}),
    );

    let out = keenable(&home, &base, &["status", "--json"], None).await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_key_hidden(&out);
    let data = json_out(&out);
    assert_eq!(
        data,
        json!({
            "authenticated": true,
            "key_source": "config",
            "key": MASKED,
            "api_url": base,
            "user": {"email": "dev@example.com", "display_name": "Ada Lovelace"},
            "org": {"id": "org_456", "name": "Example Inc"},
            "balance": {"available": "12.34", "currency": "usd"},
            "billing_url": "https://keenable.ai/console/billing",
            "default_search_mode": "realtime",
            "forced_search_mode": null,
            "cli_version": env!("CARGO_PKG_VERSION"),
        })
    );
    assert!(text(&out.stderr).is_empty(), "{}", text(&out.stderr));
    let mut seen: Vec<(String, String, Option<String>)> = log
        .lock()
        .unwrap()
        .iter()
        .map(|s| (s.method.clone(), s.path.clone(), s.api_key.clone()))
        .collect();
    seen.sort();
    assert_eq!(
        seen,
        [
            ("GET".into(), "/v1/auth/user".into(), Some(KEY.into())),
            ("GET".into(), "/v1/billing".into(), Some(KEY.into())),
        ]
    );

    // The env var wins over the saved key, and the flag over the env var.
    let env_key = "keen_env_0123456789abcdefENV1";
    let out = keenable(&home, &base, &["status", "--json"], Some(env_key)).await;
    let data = json_out(&out);
    assert_eq!(data["key_source"], "env");
    assert_eq!(data["key"], "keen_…ENV1");
    let out = keenable(
        &home,
        &base,
        &["status", "--json", "--api-key", KEY],
        Some(env_key),
    )
    .await;
    let data = json_out(&out);
    assert_eq!(data["key_source"], "flag");
    assert_eq!(data["key"], MASKED);
    assert!(
        log.lock()
            .unwrap()
            .iter()
            .filter(|s| s.api_key.as_deref() == Some(env_key))
            .count()
            == 2
    );
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn human_report_goes_to_stdout() {
    let (port, _log) = spawn_stub(ok_routes()).await;
    let base = format!("http://127.0.0.1:{port}");
    let home = temp_home("human");
    let out = keenable(&home, &base, &["status", "--api-key", KEY], None).await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_key_hidden(&out);
    let stdout = text(&out.stdout);
    for want in [
        "Logged in to Example Inc as dev@example.com",
        &format!("Key: {MASKED} (from --api-key)"),
        "Balance: $12.34 (https://keenable.ai/console/billing)",
        &format!("API: {base}"),
        "Default mode: not set",
    ] {
        assert!(stdout.contains(want), "missing {want:?} in:\n{stdout}");
    }
    // The header stays on stderr, and stdout has no escape codes.
    let stderr = text(&out.stderr);
    assert!(stderr.contains("keenable status"), "{stderr}");
    assert!(!stdout.contains("keenable status"), "{stdout}");
    assert!(!stdout.contains('\x1b'), "{stdout:?}");
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn a_forced_search_mode_is_reported() {
    let (port, _log) = spawn_stub(ok_routes()).await;
    let base = format!("http://127.0.0.1:{port}");
    let home = temp_home("forced");
    write_config(
        &home,
        &json!({"api_keys": {&base: KEY}, "default_search_mode": "realtime", "forced_search_mode": "pro"}),
    );
    let out = keenable(&home, &base, &["status", "--json"], None).await;
    let data = json_out(&out);
    assert_eq!(data["default_search_mode"], "realtime");
    assert_eq!(data["forced_search_mode"], "pro");
    let out = keenable(&home, &base, &["status"], None).await;
    let stdout = text(&out.stdout);
    assert!(
        stdout.contains("Search mode: pro (forced in keenable config; --mode is ignored)"),
        "{stdout}"
    );
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn a_server_error_that_echoes_the_key_is_masked() {
    let echoed = json!({
        "error": format!("Invalid API key {KEY}"),
        "message": format!("Key {KEY} was revoked."),
        "fix": format!("Replace {KEY}."),
        "type": "authentication_error",
        "code": "invalid_api_key"
    })
    .to_string();
    let (port, _log) = spawn_stub(vec![
        ("/v1/auth/user", 401, echoed.clone()),
        ("/v1/billing", 401, echoed),
    ])
    .await;
    let base = format!("http://127.0.0.1:{port}");
    let home = temp_home("echo");
    for args in [
        &["status", "--json"][..],
        &["status"][..],
        &["status", "-v"][..],
    ] {
        let out = keenable(&home, &base, args, Some(KEY)).await;
        assert_eq!(out.status.code(), Some(3), "{args:?}");
        assert_key_hidden(&out);
        let all = text(&out.stdout) + &text(&out.stderr);
        assert!(all.contains(MASKED), "{args:?}: {all}");
    }
    // The billing warning is masked too.
    let echo_billing =
        json!({"error": format!("no balance for {KEY}"), "type": "api_error"}).to_string();
    let (port, _log) = spawn_stub(vec![
        ("/v1/auth/user", 200, user_body()),
        ("/v1/billing", 500, echo_billing),
    ])
    .await;
    let base = format!("http://127.0.0.1:{port}");
    for args in [&["status", "--json"][..], &["status"][..]] {
        let out = keenable(&home, &base, args, Some(KEY)).await;
        assert_eq!(out.status.code(), Some(0), "{args:?}");
        assert_key_hidden(&out);
        assert!(text(&out.stderr).contains(MASKED), "{}", text(&out.stderr));
    }
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn a_successful_answer_that_echoes_the_key_is_masked() {
    let billing = json!({
        "account": {
            "balance": {"available": {"amount_decimal": "1.00", "currency": "usd"}},
            "billing_url": format!("https://keenable.ai/console/billing?key={KEY}")
        }
    })
    .to_string();
    let user =
        json!({"org_id": "org_1", "org_name": format!("Org of {KEY}"), "email": null}).to_string();
    let (port, _log) = spawn_stub(vec![
        ("/v1/auth/user", 200, user),
        ("/v1/billing", 200, billing),
    ])
    .await;
    let base = format!("http://127.0.0.1:{port}");
    let home = temp_home("echo200");
    for args in [&["status", "--json"][..], &["status"][..]] {
        let out = keenable(&home, &base, args, Some(KEY)).await;
        assert_eq!(
            out.status.code(),
            Some(0),
            "{args:?}: {}",
            text(&out.stderr)
        );
        assert_key_hidden(&out);
        assert!(
            text(&out.stdout).contains(&format!("billing?key={MASKED}")),
            "{}",
            text(&out.stdout)
        );
    }
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn an_unreadable_config_is_an_error_not_keyless() {
    let (port, log) = spawn_stub(ok_routes()).await;
    let base = format!("http://127.0.0.1:{port}");
    let home = temp_home("badconfig");
    std::fs::write(home.join(".keenable/config.json"), "{not json").unwrap();
    let out = keenable(&home, &base, &["status", "--json"], None).await;
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    let data = json_out(&out);
    assert_eq!(data["error"], "Could not read the config");
    assert!(data.get("tier").is_none(), "{data}");
    let out = keenable(&home, &base, &["status"], None).await;
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("Could not read the config"));
    // With a key override the config is not needed: status still works.
    let out = keenable(&home, &base, &["status", "--json"], Some(KEY)).await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(json_out(&out)["authenticated"], true);
    assert_eq!(log.lock().unwrap().len(), 2);
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn an_identity_answer_without_an_org_is_not_logged_in() {
    for body in ["{}", "null", r#"{"email": "dev@example.com"}"#] {
        let (port, _log) = spawn_stub(vec![
            ("/v1/auth/user", 200, body.to_string()),
            ("/v1/billing", 200, billing_body()),
        ])
        .await;
        let base = format!("http://127.0.0.1:{port}");
        let home = temp_home("noorg");
        let out = keenable(&home, &base, &["status", "--json"], Some(KEY)).await;
        assert_eq!(out.status.code(), Some(1), "{body}: {}", text(&out.stderr));
        let data = json_out(&out);
        assert_eq!(data["error"], "Unexpected answer from the API", "{body}");
        assert!(data.get("authenticated").is_none(), "{data}");
        let out = keenable(&home, &base, &["status"], Some(KEY)).await;
        assert_eq!(out.status.code(), Some(1));
        assert!(
            !text(&out.stdout).contains("Logged in"),
            "{}",
            text(&out.stdout)
        );
        std::fs::remove_dir_all(&home).ok();
    }
}

#[tokio::test]
async fn billing_failure_keeps_identity_and_exits_0() {
    let (port, _log) = spawn_stub(vec![
        ("/v1/auth/user", 200, user_body()),
        (
            "/v1/billing",
            500,
            json!({"error": "Balance check unavailable", "type": "api_error", "code": "balance_check_unavailable"}).to_string(),
        ),
    ])
    .await;
    let base = format!("http://127.0.0.1:{port}");
    let home = temp_home("billing500");

    let out = keenable(&home, &base, &["status", "--json"], Some(KEY)).await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let data = json_out(&out);
    assert_eq!(data["authenticated"], true);
    assert_eq!(data["org"]["name"], "Example Inc");
    assert_eq!(data["balance"], Value::Null);
    assert_eq!(data["billing_url"], Value::Null);
    let stderr = text(&out.stderr);
    assert!(
        stderr.starts_with("warning: could not read the balance: Balance check unavailable"),
        "{stderr}"
    );
    assert_eq!(stderr.lines().count(), 1, "{stderr}");

    let out = keenable(&home, &base, &["status"], Some(KEY)).await;
    assert_eq!(out.status.code(), Some(0));
    assert!(
        text(&out.stdout).contains("Logged in to Example Inc"),
        "{}",
        text(&out.stdout)
    );
    let stderr = text(&out.stderr);
    assert!(
        stderr.contains("Balance unavailable: Balance check unavailable"),
        "{stderr}"
    );
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn rejected_key_is_the_standard_api_error_exit_3() {
    let rejected = json!({
        "error": "Invalid API key",
        "message": "The API key is not valid.",
        "type": "authentication_error",
        "code": "invalid_api_key"
    })
    .to_string();
    let (port, _log) = spawn_stub(vec![
        ("/v1/auth/user", 401, rejected.clone()),
        ("/v1/billing", 401, rejected),
    ])
    .await;
    let base = format!("http://127.0.0.1:{port}");
    let home = temp_home("401");

    let out = keenable(&home, &base, &["status", "--json"], Some(KEY)).await;
    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stderr));
    assert_key_hidden(&out);
    let data = json_out(&out);
    assert_eq!(data["error"], "Invalid API key");
    assert_eq!(data["code"], "invalid_api_key");
    assert_eq!(data["request_id"], "req_stub");
    assert!(
        data["hint"].as_str().unwrap().contains("keenable login"),
        "{data}"
    );
    assert_eq!(
        text(&out.stderr),
        "error: Invalid API key: The API key is not valid.\n"
    );

    let out = keenable(&home, &base, &["status"], Some(KEY)).await;
    assert_eq!(out.status.code(), Some(3));
    assert!(out.stdout.is_empty());
    let stderr = text(&out.stderr);
    assert!(stderr.contains("Invalid API key"), "{stderr}");
    assert!(stderr.contains("keenable login"), "{stderr}");
    assert!(!stderr.contains("Logged in"), "{stderr}");
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn keyless_reports_the_free_tier_without_a_request() {
    let (port, log) = spawn_stub(ok_routes()).await;
    let base = format!("http://127.0.0.1:{port}");
    let home = temp_home("keyless");

    let out = keenable(&home, &base, &["status", "--json"], None).await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let data = json_out(&out);
    assert_eq!(data["authenticated"], false);
    assert_eq!(data["key_source"], Value::Null);
    assert_eq!(data["tier"], "keyless");
    assert_eq!(data["api_url"], base);
    assert!(data["hint"].as_str().unwrap().contains("keenable login"));

    let out = keenable(&home, &base, &["status"], None).await;
    assert_eq!(out.status.code(), Some(0));
    let stderr = text(&out.stderr);
    assert!(
        stderr.contains("Not logged in — search and fetch use the free tier"),
        "{stderr}"
    );
    assert!(stderr.contains("keenable login"), "{stderr}");
    assert!(
        text(&out.stdout).contains(&format!("API: {base}")),
        "{}",
        text(&out.stdout)
    );

    // A blank KEENABLE_API_KEY is ignored with a warning, as for search.
    let out = keenable(&home, &base, &["status", "--json"], Some("  ")).await;
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(json_out(&out)["authenticated"], false);
    assert!(text(&out.stderr).contains("KEENABLE_API_KEY is set but empty"));

    assert!(log.lock().unwrap().is_empty(), "{:?}", log.lock().unwrap());
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn blank_api_key_flag_is_an_error() {
    let (port, log) = spawn_stub(ok_routes()).await;
    let base = format!("http://127.0.0.1:{port}");
    let home = temp_home("blankflag");
    let out = keenable(&home, &base, &["status", "--json", "--api-key", ""], None).await;
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(json_out(&out)["error"], "Empty API key");
    assert!(log.lock().unwrap().is_empty());
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn production_key_is_reported_but_never_sent_to_an_override() {
    let (port, log) = spawn_stub(ok_routes()).await;
    let base = format!("http://127.0.0.1:{port}");
    let home = temp_home("otherbase");
    write_config(&home, &json!({"api_key": KEY}));

    let out = keenable(&home, &base, &["status", "--json"], None).await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_key_hidden(&out);
    let data = json_out(&out);
    assert_eq!(data["authenticated"], false);
    assert_eq!(data["key_source"], Value::Null);
    assert_eq!(data["key_saved_for"], json!(["https://api.keenable.ai"]));
    assert!(data.get("tier").is_none(), "{data}");
    assert!(
        data["hint"].as_str().unwrap().contains("KEENABLE_API_URL"),
        "{data}"
    );

    let out = keenable(&home, &base, &["status"], None).await;
    assert_eq!(out.status.code(), Some(0));
    assert_key_hidden(&out);
    // Word-wrapped to the terminal width: compare with spaces collapsed.
    let stderr = text(&out.stderr)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        stderr
            .contains("API keys are saved for https://api.keenable.ai only, and are not sent here"),
        "{stderr}"
    );
    assert!(log.lock().unwrap().is_empty(), "{:?}", log.lock().unwrap());
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn keys_saved_for_any_other_base_are_reported_but_never_sent() {
    let (port, log) = spawn_stub(ok_routes()).await;
    let base = format!("http://127.0.0.1:{port}");
    let home = temp_home("staging");
    // Only staging and another override have keys; status runs against a third.
    write_config(
        &home,
        &json!({"api_keys": {"https://staging.example": KEY, "http://localhost:1": KEY}}),
    );
    let out = keenable(&home, &base, &["status", "--json"], None).await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_key_hidden(&out);
    let data = json_out(&out);
    assert_eq!(data["authenticated"], false);
    assert_eq!(
        data["key_saved_for"],
        json!(["https://staging.example", "http://localhost:1"])
    );
    assert!(data.get("tier").is_none(), "{data}");
    assert!(log.lock().unwrap().is_empty(), "{:?}", log.lock().unwrap());
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn network_failure_exits_7() {
    let port = {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        listener.local_addr().unwrap().port()
    };
    let base = format!("http://127.0.0.1:{port}");
    let home = temp_home("network");
    let out = keenable(&home, &base, &["status", "--json"], Some(KEY)).await;
    assert_eq!(out.status.code(), Some(7), "{}", text(&out.stderr));
    let data = json_out(&out);
    assert_eq!(data["error"], "Request failed");
    assert!(data["hint"].is_string(), "{data}");
    assert!(data["cause"].is_string(), "{data}");
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn invalid_api_url_is_a_json_error_with_json() {
    let home = temp_home("badurl");
    let out = keenable(
        &home,
        "http://example.com",
        &["status", "--json"],
        Some(KEY),
    )
    .await;
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(json_out(&out)["error"], "Invalid KEENABLE_API_URL");
    let out = keenable(&home, "http://example.com", &["status"], Some(KEY)).await;
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    assert!(text(&out.stderr).contains("KEENABLE_API_URL"));
    std::fs::remove_dir_all(&home).ok();
}
