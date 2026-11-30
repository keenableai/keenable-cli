//! Retries and timeouts of search and fetch end to end (`--retries`,
//! `--timeout`): the built binary against a loopback stub API that plays a
//! script of answers, one per request. No request leaves the machine.

use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

/// One canned answer: a status line, extra headers and a body; or a stall
/// that never answers.
#[derive(Clone)]
enum Answer {
    Http(&'static str, &'static str, &'static str),
    Stall,
}

const SEARCH_OK: &str =
    r#"{"results":[{"title":"T","url":"https://stub.example/r","snippet":"s"}]}"#;
const FETCH_OK: &str =
    r#"{"results":[{"url":"https://example.com/","title":"Example","content":"hello"}]}"#;

/// Serve `script` in order, one answer per request; the last answer
/// repeats. Returns the port and the number of requests seen.
async fn spawn_stub(script: Vec<Answer>) -> (u16, Arc<Mutex<usize>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(0usize));
    let counter = seen.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let n = {
                let mut seen = counter.lock().unwrap();
                *seen += 1;
                *seen
            };
            let answer = script[(n - 1).min(script.len() - 1)].clone();
            tokio::spawn(async move {
                let _ = serve(stream, answer).await;
            });
        }
    });
    (port, seen)
}

async fn serve(stream: TcpStream, answer: Answer) -> std::io::Result<()> {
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
    let Answer::Http(status, headers, body) = answer else {
        tokio::time::sleep(std::time::Duration::from_secs(30)).await;
        return Ok(());
    };
    let response = format!(
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\n{headers}content-length: {}\r\nconnection: close\r\n\r\n{body}",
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

#[tokio::test]
async fn a_server_error_is_retried_and_the_retry_can_succeed() {
    let (port, seen) = spawn_stub(vec![
        Answer::Http("503 Service Unavailable", "", ""),
        Answer::Http("200 OK", "", SEARCH_OK),
    ])
    .await;
    let home = temp_home("retry-ok");
    let out = keenable(
        &home,
        port,
        &["search", "q", "--api-key", "keen_test", "--json"],
    )
    .await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(*seen.lock().unwrap(), 2);
    let stderr = text(&out.stderr);
    assert!(
        stderr.contains(
            "warning: Request failed (HTTP 503 Service Unavailable); retrying in 1s (retry 1 of 2)"
        ),
        "{stderr}"
    );
    assert!(text(&out.stdout).contains("https://stub.example/r"));
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn a_server_error_without_a_body_names_its_status_after_the_last_retry() {
    let (port, seen) = spawn_stub(vec![Answer::Http("500 Internal Server Error", "", "")]).await;
    let home = temp_home("retry-500");
    let out = keenable(
        &home,
        port,
        &[
            "search",
            "q",
            "--api-key",
            "keen_test",
            "--json",
            "--retries",
            "1",
        ],
    )
    .await;
    assert_eq!(out.status.code(), Some(9), "{}", text(&out.stderr));
    assert_eq!(*seen.lock().unwrap(), 2);
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        v["error"],
        "Request failed (HTTP 500 Internal Server Error)"
    );
    assert!(text(&out.stderr).contains("error: Request failed (HTTP 500 Internal Server Error)"));
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn retries_zero_sends_one_request() {
    let (port, seen) = spawn_stub(vec![Answer::Http("502 Bad Gateway", "", "")]).await;
    let home = temp_home("retry-0");
    let out = keenable(
        &home,
        port,
        &["search", "q", "--api-key", "keen_test", "--retries", "0"],
    )
    .await;
    assert_eq!(out.status.code(), Some(9), "{}", text(&out.stderr));
    assert_eq!(*seen.lock().unwrap(), 1);
    assert!(!text(&out.stderr).contains("retrying"));
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn a_429_waits_for_a_short_retry_after_but_not_a_long_one() {
    let (port, seen) = spawn_stub(vec![
        Answer::Http(
            "429 Too Many Requests",
            "retry-after: 1\r\n",
            r#"{"error":"Too Many Requests"}"#,
        ),
        Answer::Http("200 OK", "", SEARCH_OK),
    ])
    .await;
    let home = temp_home("retry-429");
    let started = std::time::Instant::now();
    let out = keenable(&home, port, &["search", "q", "--api-key", "keen_test"]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(started.elapsed() >= std::time::Duration::from_secs(1));
    assert_eq!(*seen.lock().unwrap(), 2);

    let (port, seen) = spawn_stub(vec![Answer::Http(
        "429 Too Many Requests",
        "retry-after: 600\r\n",
        r#"{"error":"Too Many Requests"}"#,
    )])
    .await;
    let out = keenable(&home, port, &["search", "q", "--api-key", "keen_test"]).await;
    assert_eq!(out.status.code(), Some(4), "{}", text(&out.stderr));
    assert_eq!(*seen.lock().unwrap(), 1);
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn a_keyed_fetch_never_resends_after_a_server_error() {
    let (port, seen) = spawn_stub(vec![
        Answer::Http("500 Internal Server Error", "", ""),
        Answer::Http("200 OK", "", FETCH_OK),
    ])
    .await;
    let home = temp_home("retry-fetch");
    let out = keenable(
        &home,
        port,
        &["fetch", "https://example.com/", "--api-key", "keen_test"],
    )
    .await;
    assert_eq!(out.status.code(), Some(9), "{}", text(&out.stderr));
    assert_eq!(*seen.lock().unwrap(), 1);
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn timeout_gives_up_on_a_stalled_server_and_is_not_retried() {
    let (port, seen) = spawn_stub(vec![Answer::Stall]).await;
    let home = temp_home("retry-stall");
    let started = std::time::Instant::now();
    let out = keenable(
        &home,
        port,
        &["search", "q", "--api-key", "keen_test", "--timeout", "1"],
    )
    .await;
    assert_eq!(out.status.code(), Some(7), "{}", text(&out.stderr));
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
    assert_eq!(*seen.lock().unwrap(), 1);
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn out_of_range_values_are_usage_errors() {
    let home = temp_home("retry-usage");
    for args in [
        ["search", "q", "--timeout", "0"],
        ["search", "q", "--timeout", "301"],
        ["search", "q", "--retries", "11"],
    ] {
        let out = keenable(&home, 9, &args).await;
        assert_eq!(out.status.code(), Some(2), "{args:?}");
    }
    std::fs::remove_dir_all(&home).ok();
}
