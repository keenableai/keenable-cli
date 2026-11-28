//! `keenable doctor` end to end: the built binary against a loopback stub
//! API whose answers each test picks, under an isolated `KEENABLE_HOME`.
//! No request leaves the machine.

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

fn keyless_billing_body() -> String {
    json!({
        "object": "billing",
        "prices": [],
        "account": null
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
        "kn-doctor-{name}-{}-{}",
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
        format!("keenable {}", env!("CARGO_PKG_VERSION"))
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
        "✓  Daemon: Not running",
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
        format!(
            "The stored API key was saved for https://api.keenable.ai and is not sent to {base}"
        )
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
        "keenable-old": {"url": "https://api.keenable.ai/mcp"},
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
    assert_eq!(clients["fix"], "Run `keenable configure-mcp --all`");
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
            "Duplicate entries: keenable-old",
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
    assert!(
        stderr.contains("Cursor: Duplicate entries: keenable-old"),
        "{stderr}"
    );
    assert!(stderr.contains("Devin Desktop: not configured"), "{stderr}");
    std::fs::remove_dir_all(&home).ok();
}
