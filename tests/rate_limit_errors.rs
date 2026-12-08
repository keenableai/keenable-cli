//! Rate-limit and out-of-credits errors end to end: the built binary against
//! a loopback stub API (`KEENABLE_API_URL`) that answers every request with
//! one canned answer (an error, or a malformed or billed 200). No request
//! leaves the machine.

use std::path::{Path, PathBuf};
use std::process::Output;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

const CONSOLE_URL: &str = "https://keenable.ai/console";

/// Answer every request with `status`, the extra `headers` and the JSON `body`.
async fn spawn_stub(status: &'static str, headers: &'static str, body: String) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let body = body.clone();
            tokio::spawn(async move {
                let _ = serve(stream, status, headers, &body).await;
            });
        }
    });
    port
}

async fn serve(stream: TcpStream, status: &str, headers: &str, body: &str) -> std::io::Result<()> {
    let mut stream = BufReader::new(stream);
    let mut line = String::new();
    stream.read_line(&mut line).await?;
    let mut content_length = 0usize;
    loop {
        line.clear();
        if stream.read_line(&mut line).await? == 0 || line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            content_length = value.trim().parse().unwrap_or(0);
        }
    }
    let mut request_body = vec![0; content_length];
    stream.read_exact(&mut request_body).await?;
    let response = format!(
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\nx-request-id: req_stub\r\n{headers}content-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.get_mut().write_all(response.as_bytes()).await?;
    stream.get_mut().shutdown().await
}

/// A fresh `KEENABLE_HOME`. Under /tmp on Unix: the daemon socket path must
/// stay below the 104-byte macOS limit, which the default temp dir breaks.
fn temp_home(name: &str) -> PathBuf {
    let root = if cfg!(unix) {
        PathBuf::from("/tmp")
    } else {
        std::env::temp_dir()
    };
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = root.join(format!(
        "kn-{name}-{}-{}",
        std::process::id(),
        nanos % 1_000_000_000
    ));
    std::fs::create_dir_all(dir.join(".keenable")).unwrap();
    // A fresh update-check cache, so -p never asks GitHub for a release.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    std::fs::write(
        dir.join(".keenable/.update_check"),
        serde_json::json!({"last_check": now, "latest_version": "0.0.0"}).to_string(),
    )
    .unwrap();
    dir
}

async fn keenable(home: &Path, port: u16, args: &[&str]) -> Output {
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_keenable"));
    cmd.args(args)
        .env("KEENABLE_HOME", home)
        .env("KEENABLE_API_URL", format!("http://127.0.0.1:{port}"))
        .env("KEENABLE_APP_TITLE", "keenable-cli-test")
        .env("NO_COLOR", "1")
        // The stub is on loopback: bypass any proxy, including the macOS and
        // Windows system proxy the system-proxy feature reads.
        .env("NO_PROXY", "127.0.0.1,localhost")
        .env("no_proxy", "127.0.0.1,localhost")
        .stdin(std::process::Stdio::null())
        // A hung command must not outlive the test that timed out on it.
        .kill_on_drop(true);
    for var in [
        "KEENABLE_API_KEY",
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "all_proxy",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        // Forces colour even with NO_COLOR set.
        "CLICOLOR_FORCE",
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

/// Pretty output wraps long lines; compare without the wrapping.
fn unwrapped(bytes: &[u8]) -> String {
    text(bytes).split_whitespace().collect::<Vec<_>>().join(" ")
}

fn keys(v: &serde_json::Value) -> Vec<String> {
    v.as_object().unwrap().keys().cloned().collect()
}

/// Stop the home's daemons (keyless calls start one) and remove the home.
async fn cleanup(home: &Path, port: u16) {
    keenable(home, port, &["logout"]).await;
    std::fs::remove_dir_all(home).ok();
}

#[tokio::test]
async fn keyless_429_has_a_readable_wait_and_billing_url() {
    let body = r#"{"error":"Rate limit exceeded","message":"Too many requests."}"#;
    let port = spawn_stub("429 Too Many Requests", "retry-after: 622\r\n", body.into()).await;
    let home = temp_home("ratelimit");
    let hint = "Retry after 10m 22s (622s), or run `keenable login` for a higher limit.";

    // YAML (through the daemon on Unix): billing_url comes after the hint.
    let out = keenable(&home, port, &["search", "q"]).await;
    assert_eq!(out.status.code(), Some(4), "{}", text(&out.stderr));
    let yaml: serde_yaml::Mapping = serde_yaml::from_slice(&out.stdout).unwrap();
    let yaml_keys: Vec<&str> = yaml.keys().map(|k| k.as_str().unwrap()).collect();
    assert_eq!(
        yaml_keys,
        [
            "error",
            "message",
            "retry_after",
            "request_id",
            "hint",
            "billing_url",
            "status"
        ]
    );
    assert_eq!(yaml["retry_after"], 622);
    assert_eq!(yaml["hint"], hint);
    assert_eq!(yaml["billing_url"], CONSOLE_URL);
    assert_eq!(
        text(&out.stderr),
        "error: Rate limit exceeded: Too many requests. Retry after 10m 22s (622s)\n"
    );

    // JSON: the same object.
    let out = keenable(&home, port, &["search", "q", "--json"]).await;
    assert_eq!(out.status.code(), Some(4));
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(keys(&json), yaml_keys);
    assert_eq!(json["hint"], hint);
    assert_eq!(json["billing_url"], CONSOLE_URL);

    // Pretty: the wait and the login hint; no credits line on a 429.
    let out = keenable(&home, port, &["fetch", "https://example.com", "-p"]).await;
    assert_eq!(out.status.code(), Some(4));
    let stderr = unwrapped(&out.stderr);
    assert!(
        stderr.contains("Retry after 10m 22s (622s), or run keenable login for a higher limit."),
        "{stderr}"
    );
    assert!(!stderr.contains("Add credits"), "{stderr}");
    assert!(text(&out.stdout).is_empty());
    cleanup(&home, port).await;
}

#[tokio::test]
async fn keyed_429_has_no_billing_url() {
    let body = r#"{"error":"Rate limit exceeded","type":"rate_limit_error","code":"rate_limit_per_second","message":"Too many requests.","fix":"Wait for Retry-After, then retry."}"#;
    let port = spawn_stub(
        "429 Too Many Requests",
        "retry-after: 3720\r\n",
        body.into(),
    )
    .await;
    let home = temp_home("ratelimit-keyed");
    let out = keenable(&home, port, &["search", "q", "--api-key", "keen_test"]).await;
    assert_eq!(out.status.code(), Some(4), "{}", text(&out.stderr));
    let yaml: serde_json::Value = serde_yaml::from_slice(&out.stdout).unwrap();
    assert_eq!(
        yaml["hint"],
        "Rate limit reached for your API key. Retry after 1h 2m (3720s), or run `keenable login` to switch accounts."
    );
    assert!(yaml.get("billing_url").is_none(), "{yaml}");
    // A 3720s wait is over the retry limit: one attempt, the status last.
    assert_eq!(keys(&yaml).last().map(String::as_str), Some("status"));
    assert!(yaml.get("attempts").is_none(), "{yaml}");
    assert_eq!(
        text(&out.stderr),
        "error: Rate limit exceeded: Too many requests. Retry after 1h 2m (3720s)\n"
    );
    cleanup(&home, port).await;
}

#[tokio::test]
async fn keenable_side_429_takes_the_server_fix_and_no_billing_url() {
    let body = r#"{"error":"Rate limit exceeded","type":"rate_limit_error","code":"search_rate_limited","message":"Search is briefly rate-limited on the Keenable side, not by your own limit.","fix":"Search is briefly rate-limited on our side; this is not your own limit. Wait for Retry-After and retry."}"#;
    let port = spawn_stub("429 Too Many Requests", "retry-after: 90\r\n", body.into()).await;
    let home = temp_home("ratelimit-ours");
    let out = keenable(&home, port, &["search", "q", "--json"]).await;
    assert_eq!(out.status.code(), Some(4), "{}", text(&out.stderr));
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        json["hint"],
        "Retry after 1m 30s (90s). Search is briefly rate-limited on our side; this is not your own limit. Wait for Retry-After and retry."
    );
    assert!(json.get("billing_url").is_none(), "{json}");
    cleanup(&home, port).await;
}

#[tokio::test]
async fn out_of_credits_points_at_where_to_add_them() {
    let body = r#"{"error":"Insufficient credits","type":"billing_error","code":"insufficient_credits","message":"This month's free requests and the purchased credits are used up.","fix":"Retrying returns the same 402 until credits are added.","docs_url":"https://docs.keenable.ai/errors#insufficient-credits"}"#;
    let port = spawn_stub("402 Payment Required", "", body.into()).await;
    let home = temp_home("credits");

    let out = keenable(&home, port, &["search", "q", "--api-key", "keen_test"]).await;
    assert_eq!(out.status.code(), Some(5), "{}", text(&out.stderr));
    let yaml: serde_json::Value = serde_yaml::from_slice(&out.stdout).unwrap();
    assert_eq!(
        keys(&yaml),
        [
            "error",
            "type",
            "code",
            "message",
            "fix",
            "docs_url",
            "request_id",
            "hint",
            "billing_url",
            "status"
        ]
    );
    assert_eq!(yaml["billing_url"], CONSOLE_URL);
    // The summary line is unchanged for statuses other than 429.
    assert_eq!(
        text(&out.stderr),
        "error: Insufficient credits: This month's free requests and the purchased credits are used up.\n"
    );

    let out = keenable(
        &home,
        port,
        &["search", "q", "--api-key", "keen_test", "-p"],
    )
    .await;
    assert_eq!(out.status.code(), Some(5));
    let stderr = unwrapped(&out.stderr);
    assert!(
        stderr.contains("Out of credits. Add credits at"),
        "{stderr}"
    );
    assert!(
        stderr.contains(&format!("Add credits: {CONSOLE_URL}")),
        "{stderr}"
    );
    cleanup(&home, port).await;
}

#[tokio::test]
async fn out_of_credits_uses_the_billing_url_the_server_sent() {
    let body = r#"{"error":"Insufficient credits","type":"billing_error","code":"insufficient_credits","message":"Credits are used up.","billing_url":"https://app.keenable.ai/console/billing"}"#;
    let port = spawn_stub("402 Payment Required", "", body.into()).await;
    let home = temp_home("credits-url");
    let out = keenable(
        &home,
        port,
        &[
            "fetch",
            "https://example.com",
            "--api-key",
            "keen_test",
            "--json",
        ],
    )
    .await;
    assert_eq!(out.status.code(), Some(5), "{}", text(&out.stderr));
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        json["billing_url"],
        "https://app.keenable.ai/console/billing"
    );
    // The hint names the same page, not the default console URL.
    let hint = json["hint"].as_str().unwrap();
    assert!(
        hint.contains("Add credits at https://app.keenable.ai/console/billing;"),
        "{hint}"
    );

    // With -p, the hint and the `Add credits:` line agree.
    let out = keenable(
        &home,
        port,
        &[
            "fetch",
            "https://example.com",
            "--api-key",
            "keen_test",
            "-p",
        ],
    )
    .await;
    assert_eq!(out.status.code(), Some(5));
    let stderr = unwrapped(&out.stderr);
    assert!(
        stderr.contains("Add credits at https://app.keenable.ai/console/billing;"),
        "{stderr}"
    );
    assert!(
        stderr.contains("Add credits: https://app.keenable.ai/console/billing"),
        "{stderr}"
    );
    assert!(!stderr.contains(CONSOLE_URL), "{stderr}");
    cleanup(&home, port).await;
}

#[tokio::test]
async fn a_fetched_result_that_is_not_a_page_is_a_parse_error() {
    let body = r#"{"results":["invalid page"],"usage":{}}"#;
    let port = spawn_stub("200 OK", "", body.into()).await;
    let home = temp_home("notapage");
    for key in [None, Some("keen_test")] {
        let mut args = vec!["fetch", "https://example.com", "--json"];
        if let Some(key) = key {
            args.extend(["--api-key", key]);
        }
        let out = keenable(&home, port, &args).await;
        assert_eq!(out.status.code(), Some(1), "{key:?}: {}", text(&out.stderr));
        let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(json["error"], "Failed to parse response", "{key:?}");
        assert_eq!(json["message"], "The fetched result is not a page object.");
        assert_eq!(
            text(&out.stderr),
            "error: Failed to parse response: The fetched result is not a page object.\n"
        );
    }
    cleanup(&home, port).await;
}

#[tokio::test]
async fn pretty_search_prints_a_whole_dollar_balance() {
    let body = r#"{"results":[],"usage":{"balance":{"amount":12,"currency":"usd"}}}"#;
    let port = spawn_stub("200 OK", "", body.into()).await;
    let home = temp_home("balance");
    let out = keenable(
        &home,
        port,
        &["search", "q", "-p", "--api-key", "keen_test"],
    )
    .await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let stderr = unwrapped(&out.stderr);
    assert!(
        stderr.contains(&format!("Balance left: $12 ({CONSOLE_URL})")),
        "{stderr}"
    );
    cleanup(&home, port).await;
}
