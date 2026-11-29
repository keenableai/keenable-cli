//! `keenable status` end to end: the built binary against a loopback stub
//! API whose answers each test picks. No request leaves the machine.

use std::path::{Path, PathBuf};
use std::process::Output;

use serde_json::{Value, json};

mod common;
use common::*;
use tokio::net::TcpListener;

const MASKED: &str = "keen_…wxyz";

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

fn temp_home(name: &str) -> PathBuf {
    common::temp_home("status", name)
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
async fn human_output_goes_to_stderr() {
    let (port, _log) = spawn_stub(ok_routes()).await;
    let base = format!("http://127.0.0.1:{port}");
    let home = temp_home("human");
    let out = keenable(&home, &base, &["status", "--api-key", KEY], None).await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(out.stdout.is_empty(), "{}", text(&out.stdout));
    assert_key_hidden(&out);
    let stderr = text(&out.stderr);
    for want in [
        "keenable status",
        "Logged in to Example Inc as dev@example.com",
        &format!("Key: {MASKED} (from --api-key)"),
        "Balance: $12.34 (https://keenable.ai/console/billing)",
        &format!("API: {base}"),
        "Default mode: not set",
    ] {
        assert!(stderr.contains(want), "missing {want:?} in:\n{stderr}");
    }
    std::fs::remove_dir_all(&home).ok();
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
    let stderr = text(&out.stderr);
    assert!(stderr.contains("Logged in to Example Inc"), "{stderr}");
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
    assert_eq!(data["key_saved_for"], "https://api.keenable.ai");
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
        stderr.contains("saved for https://api.keenable.ai and is not sent here"),
        "{stderr}"
    );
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
