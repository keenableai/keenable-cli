//! `keenable doctor` end to end: the built binary against a loopback stub
//! API whose answers each test picks, under an isolated `KEENABLE_HOME`.
//! No request leaves the machine.

use std::path::{Path, PathBuf};
use std::process::Output;

use serde_json::{Value, json};

mod common;
use common::*;
use tokio::net::TcpListener;

fn keyless_billing_body() -> String {
    json!({
        "object": "billing",
        "prices": [],
        "account": null
    })
    .to_string()
}

fn temp_home(name: &str) -> PathBuf {
    common::temp_home("doctor", name)
}

/// Run the binary with `KEENABLE_API_URL` set and `KEENABLE_API_KEY` set to
/// `key_env` (or unset).
async fn keenable(home: &Path, api_url: &str, args: &[&str], key_env: Option<&str>) -> Output {
    keenable_with(home, api_url, args, key_env, &[]).await
}

/// `keenable` with extra environment variables set.
async fn keenable_with(
    home: &Path,
    api_url: &str,
    args: &[&str],
    key_env: Option<&str>,
    extra_env: &[(&str, &str)],
) -> Output {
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
        "NO_PROXY",
        "no_proxy",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
    ] {
        cmd.env_remove(var);
    }
    for (name, value) in extra_env {
        cmd.env(name, value);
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
        ("/v1/billing", 200, keyless_billing_body()),
    ]
}

/// The check named `name` in a `--json` report.
fn check<'a>(report: &'a Value, name: &str) -> &'a Value {
    report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == name)
        .unwrap_or_else(|| panic!("no {name} check in {report}"))
}

fn status_of<'a>(report: &'a Value, name: &str) -> &'a str {
    check(report, name)["status"].as_str().unwrap()
}

fn seen(log: &Log) -> Vec<(String, String, Option<String>)> {
    let mut seen: Vec<_> = log
        .lock()
        .unwrap()
        .iter()
        .map(|s| (s.method.clone(), s.path.clone(), s.api_key.clone()))
        .collect();
    seen.sort();
    seen
}

const ALL_CHECKS: [&str; 8] = [
    "cli_version",
    "api_url",
    "certificates",
    "proxy",
    "api_reachable",
    "api_key",
    "daemon",
    "mcp_clients",
];

#[tokio::test]
async fn healthy_setup_passes_every_check() {
    let (port, log) = spawn_stub(ok_routes()).await;
    let base = format!("http://127.0.0.1:{port}");
    let home = temp_home("healthy");
    write_config(&home, &json!({"api_keys": {&base: KEY}}));

    let out = keenable(&home, &base, &["doctor", "--json"], None).await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_key_hidden(&out);
    let report = json_out(&out);
    assert_eq!(report["ok"], true, "{report}");
    let names: Vec<&str> = report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ALL_CHECKS);
    for name in ALL_CHECKS {
        assert_eq!(status_of(&report, name), "ok", "{name}: {report}");
        assert!(check(&report, name).get("fix").is_none(), "{report}");
    }
    assert_eq!(
        check(&report, "cli_version")["message"],
        format!("keenable {}, the latest version", env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(
        check(&report, "api_url")["message"],
        format!("{base} (from KEENABLE_API_URL)")
    );
    assert_eq!(
        check(&report, "proxy")["message"],
        "None (direct connection)"
    );
    let reachable = check(&report, "api_reachable")["message"].as_str().unwrap();
    assert!(
        reachable.starts_with(&format!("{base} answered in ")),
        "{reachable}"
    );
    assert_eq!(
        check(&report, "api_key")["message"],
        "Logged in to Example Inc as dev@example.com (key keen_…wxyz from ".to_string()
            + &home.join(".keenable/config.json").display().to_string()
            + ")"
    );
    assert_eq!(
        check(&report, "mcp_clients")["message"],
        "No supported clients detected"
    );
    assert_eq!(check(&report, "mcp_clients")["clients"], json!([]));
    // The reachability probe is keyless; only the key check carries the key.
    assert_eq!(
        seen(&log),
        [
            ("GET".into(), "/v1/auth/user".into(), Some(KEY.into())),
            ("GET".into(), "/v1/billing".into(), None),
        ]
    );
    // Doctor starts no daemon.
    let leftovers: Vec<_> = std::fs::read_dir(home.join(".keenable"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("daemon"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");

    // Human output: one line per check on stderr, nothing on stdout.
    let out = keenable(&home, &base, &["doctor"], None).await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(out.stdout.is_empty(), "{}", text(&out.stdout));
    let stderr = text(&out.stderr);
    for want in [
        "keenable doctor",
        "✓  CLI version: keenable",
        "✓  API address:",
        "✓  Certificates: Trusting bundled Mozilla roots",
        "✓  Proxy: None (direct connection)",
        "✓  API reachable:",
        "✓  API key: Logged in to Example Inc",
        // "Not running" on Linux; "Not used" where no daemon runs.
        "✓  Daemon: ",
        "✓  MCP clients: No supported clients detected",
        "All checks passed",
    ] {
        assert!(stderr.contains(want), "missing {want:?} in:\n{stderr}");
    }
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn rejected_key_fails_with_the_login_fix() {
    let rejected = json!({
        "error": "Invalid API key",
        "message": "The API key is not valid.",
        "type": "authentication_error",
        "code": "invalid_api_key"
    })
    .to_string();
    let (port, _log) = spawn_stub(vec![
        ("/v1/auth/user", 401, rejected),
        ("/v1/billing", 200, keyless_billing_body()),
    ])
    .await;
    let base = format!("http://127.0.0.1:{port}");
    let home = temp_home("rejected");

    let out = keenable(&home, &base, &["doctor", "--json"], Some(KEY)).await;
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    assert_key_hidden(&out);
    let report = json_out(&out);
    assert_eq!(report["ok"], false);
    let key = check(&report, "api_key");
    assert_eq!(key["status"], "fail");
    assert_eq!(
        key["message"],
        "The key keen_…wxyz from KEENABLE_API_KEY was rejected: Invalid API key: The API key is not valid."
    );
    assert!(
        key["fix"].as_str().unwrap().contains("keenable login"),
        "{key}"
    );
    assert_eq!(status_of(&report, "api_reachable"), "ok");

    // --api-key is checked the same way.
    let out = keenable(&home, &base, &["doctor", "--api-key", KEY], None).await;
    assert_eq!(out.status.code(), Some(1));
    assert_key_hidden(&out);
    let stderr = text(&out.stderr);
    assert!(
        stderr.contains("✗  API key: The key keen_…wxyz from --api-key"),
        "{stderr}"
    );
    assert!(stderr.contains("Fix:"), "{stderr}");
    assert!(stderr.contains("1 check failed"), "{stderr}");
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn bad_ssl_cert_file_fails_and_sends_nothing() {
    let (port, log) = spawn_stub(ok_routes()).await;
    let base = format!("http://127.0.0.1:{port}");
    let home = temp_home("badcert");
    let bad = home.join("bad.pem");
    std::fs::write(&bad, "not a certificate").unwrap();
    let bad = bad.display().to_string();

    let out = keenable_with(
        &home,
        &base,
        &["doctor", "--json"],
        Some(KEY),
        &[("SSL_CERT_FILE", &bad)],
    )
    .await;
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    let report = json_out(&out);
    assert_eq!(report["ok"], false);
    let certs = check(&report, "certificates");
    assert_eq!(certs["status"], "fail");
    let message = certs["message"].as_str().unwrap();
    assert!(
        message.starts_with(&format!("Invalid SSL_CERT_FILE: {bad}: ")),
        "{message}"
    );
    assert!(certs["fix"].as_str().unwrap().contains("SSL_CERT_FILE"));
    // Every client build fails on the file, so nothing reaches the API.
    assert_eq!(status_of(&report, "api_reachable"), "fail");
    assert!(log.lock().unwrap().is_empty(), "{:?}", seen(&log));
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn unreachable_api_fails_with_the_cause_and_a_hint() {
    let port = {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        listener.local_addr().unwrap().port()
    };
    let base = format!("http://127.0.0.1:{port}");
    let home = temp_home("unreachable");

    let out = keenable(&home, &base, &["doctor", "--json"], Some(KEY)).await;
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    let report = json_out(&out);
    let reach = check(&report, "api_reachable");
    assert_eq!(reach["status"], "fail");
    let message = reach["message"].as_str().unwrap();
    assert!(
        message.starts_with(&format!("Couldn't reach {base}: Request failed")),
        "{message}"
    );
    assert!(reach["fix"].is_string(), "{reach}");
    // The key can't be checked either: a warning, not a second failure.
    assert_eq!(status_of(&report, "api_key"), "warn");
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn keyless_warns_free_tier_and_still_exits_0() {
    let (port, log) = spawn_stub(ok_routes()).await;
    let base = format!("http://127.0.0.1:{port}");
    let home = temp_home("keyless");

    let out = keenable(&home, &base, &["doctor", "--json"], None).await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let report = json_out(&out);
    assert_eq!(report["ok"], true);
    let key = check(&report, "api_key");
    assert_eq!(key["status"], "warn");
    assert!(
        key["message"].as_str().unwrap().contains("free tier"),
        "{key}"
    );
    assert!(
        key["fix"].as_str().unwrap().contains("keenable login"),
        "{key}"
    );
    assert_eq!(seen(&log), [("GET".into(), "/v1/billing".into(), None)]);
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn production_key_is_never_sent_to_an_override() {
    let (port, log) = spawn_stub(ok_routes()).await;
    let base = format!("http://127.0.0.1:{port}");
    let home = temp_home("otherbase");
    write_config(&home, &json!({"api_key": KEY}));

    let out = keenable(&home, &base, &["doctor", "--json"], None).await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_key_hidden(&out);
    let report = json_out(&out);
    let key = check(&report, "api_key");
    assert_eq!(key["status"], "warn");
    assert_eq!(
        key["message"],
        format!("API keys are saved for https://api.keenable.ai only, and are not sent to {base}")
    );
    assert!(key["fix"].as_str().unwrap().contains("KEENABLE_API_URL"));
    assert!(
        log.lock().unwrap().iter().all(|s| s.api_key.is_none()),
        "{:?}",
        seen(&log)
    );
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn invalid_api_url_is_a_failed_check_not_an_early_exit() {
    let home = temp_home("badurl");
    let out = keenable(
        &home,
        "http://example.com",
        &["doctor", "--json"],
        Some(KEY),
    )
    .await;
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    let report = json_out(&out);
    assert_eq!(report["ok"], false);
    let url = check(&report, "api_url");
    assert_eq!(url["status"], "fail");
    assert!(
        url["message"]
            .as_str()
            .unwrap()
            .contains("KEENABLE_API_URL must be an https:// URL")
    );
    assert_eq!(
        url["fix"],
        "Fix KEENABLE_API_URL or unset it to use https://api.keenable.ai."
    );
    for name in ["api_reachable", "api_key", "daemon"] {
        assert_eq!(status_of(&report, name), "warn", "{name}");
        assert_eq!(
            check(&report, name)["message"],
            "Skipped: KEENABLE_API_URL is invalid"
        );
    }
    // The local checks still run.
    assert_eq!(status_of(&report, "certificates"), "ok");
    assert_eq!(status_of(&report, "mcp_clients"), "ok");
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn mcp_clients_are_read_and_never_written() {
    let (port, _log) = spawn_stub(ok_routes()).await;
    let base = format!("http://127.0.0.1:{port}");
    let home = temp_home("clients");
    // Cursor: configured, with a duplicate entry and a conflicting MCP.
    std::fs::create_dir_all(home.join(".cursor")).unwrap();
    let cursor = json!({"mcpServers": {
        "keenable": {"url": "https://api.keenable.ai/mcp", "type": "streamable-http"},
        "keenable-\u{1b}[31mold": {"url": "https://api.keenable.ai/mcp"},
        "tavily": {"command": "npx"}
    }})
    .to_string();
    std::fs::write(home.join(".cursor/mcp.json"), &cursor).unwrap();
    // Devin Desktop: detected, not configured. Codex: unreadable config.
    std::fs::create_dir_all(home.join(".config/devin")).unwrap();
    std::fs::create_dir_all(home.join(".codex")).unwrap();
    std::fs::write(home.join(".codex/config.toml"), "not = [valid").unwrap();

    let out = keenable(&home, &base, &["doctor", "--json"], None).await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let report = json_out(&out);
    let clients = check(&report, "mcp_clients");
    assert_eq!(clients["status"], "warn");
    // configure-mcp won't rewrite the broken Codex file: fixing it comes first.
    assert_eq!(
        clients["fix"],
        format!(
            "Fix or remove {}, then run `keenable configure-mcp --all`",
            home.join(".codex/config.toml").display()
        )
    );
    let by_name = |name: &str| {
        clients["clients"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == name)
            .unwrap_or_else(|| panic!("no {name} in {clients}"))
            .clone()
    };
    let c = by_name("Cursor");
    assert_eq!(c["flag"], "cursor");
    assert_eq!(c["configured"], true);
    assert_eq!(
        c["issues"],
        json!([
            "Duplicate entries: keenable-\u{1b}[31mold",
            "Other search MCPs found: tavily"
        ])
    );
    let d = by_name("Devin Desktop");
    assert_eq!(
        (d["configured"].clone(), d["issues"].clone()),
        (json!(false), json!([]))
    );
    let x = by_name("Codex");
    assert_eq!(x["configured"], false);
    assert!(
        x["issues"][0].as_str().unwrap().starts_with("Can't read "),
        "{x}"
    );
    // Read-only: the configs are untouched and nothing new was created.
    assert_eq!(
        std::fs::read_to_string(home.join(".cursor/mcp.json")).unwrap(),
        cursor
    );
    assert!(!home.join(".config/devin/mcp_config.json").exists());
    assert!(!home.join(".claude").exists());

    let out = keenable(&home, &base, &["doctor"], None).await;
    let stderr = text(&out.stderr);
    assert!(stderr.contains("⚠  MCP clients:"), "{stderr}");
    // An entry name can't drive the terminal.
    assert!(!stderr.contains('\u{1b}'), "{stderr:?}");
    assert!(
        stderr.contains("Cursor: Duplicate entries: keenable- [31mold"),
        "{stderr}"
    );
    assert!(stderr.contains("Devin Desktop: not configured"), "{stderr}");
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn blank_api_key_flag_is_a_failed_check_not_an_early_exit() {
    let (port, log) = spawn_stub(ok_routes()).await;
    let base = format!("http://127.0.0.1:{port}");
    let home = temp_home("blankflag");
    let out = keenable(&home, &base, &["doctor", "--json", "--api-key", ""], None).await;
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    let report = json_out(&out);
    assert_eq!(report["ok"], false);
    let key = check(&report, "api_key");
    assert_eq!(key["status"], "fail", "{report}");
    assert!(
        key["message"]
            .as_str()
            .unwrap()
            .starts_with("Empty API key"),
        "{report}"
    );
    // The other checks still ran; no key was sent anywhere.
    assert_eq!(status_of(&report, "api_reachable"), "ok");
    assert!(seen(&log).iter().all(|(_, _, key)| key.is_none()));
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn unreadable_config_fails_the_key_check() {
    let (port, log) = spawn_stub(ok_routes()).await;
    let base = format!("http://127.0.0.1:{port}");
    let home = temp_home("badconfig");
    std::fs::write(home.join(".keenable/config.json"), r#"{"api_key": "keen_"#).unwrap();
    let out = keenable(&home, &base, &["doctor", "--json"], None).await;
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    let report = json_out(&out);
    let key = check(&report, "api_key");
    assert_eq!(key["status"], "fail", "{report}");
    assert!(
        key["message"]
            .as_str()
            .unwrap()
            .starts_with("Could not read the config"),
        "{report}"
    );
    assert!(
        key["fix"].as_str().unwrap().contains("Fix the file"),
        "{report}"
    );
    assert!(seen(&log).iter().all(|(_, _, key)| key.is_none()));
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn an_unknown_latest_version_warns_and_writes_nothing() {
    // No update cache, GitHub unreachable (a proxy nothing listens on), an
    // invalid KEENABLE_API_URL and -v: still a full report, and doctor
    // writes no cache file.
    let home = common::temp_dir("doctor", "nocache");
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let out = keenable_with(
        &home,
        "http://example.com",
        &["-v", "doctor", "--json"],
        None,
        &[("HTTPS_PROXY", &proxy)],
    )
    .await;
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    let report = json_out(&out);
    assert_eq!(status_of(&report, "api_url"), "fail");
    let version = check(&report, "cli_version");
    assert_eq!(version["status"], "warn", "{report}");
    assert!(
        version["message"]
            .as_str()
            .unwrap()
            .contains("couldn't check for a newer version"),
        "{report}"
    );
    assert!(!home.join(".keenable").exists());
    std::fs::remove_dir_all(&home).ok();
}
