//! `keenable update --check` against a stand-in for the GitHub releases API.
//!
//! Each test runs the real binary with `HTTPS_PROXY` pointing at a local
//! proxy that answers `CONNECT`, terminates TLS for `api.github.com` with a
//! throwaway CA (trusted through `SSL_CERT_FILE`), and returns a canned
//! response. No request leaves the machine. `AXOUPDATER_CONFIG_PATH` points
//! at an empty directory, so there is no installer receipt.

mod common;

use std::path::{Path, PathBuf};
use std::process::Output;

use common::mitm;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;

const GITHUB_HOST: &str = "api.github.com";
const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// The request the CLI must send; anything else gets a 404.
const RELEASE_REQUEST: &str = "GET /repos/keenableai/keenable-cli/releases/latest HTTP/1.1";

/// A canned GitHub answer: status line, extra header lines, body.
#[derive(Clone)]
struct Reply {
    status: &'static str,
    headers: &'static str,
    body: String,
}

fn reply(status: &'static str, body: String) -> Reply {
    Reply {
        status,
        headers: "",
        body,
    }
}

/// A proxy whose every tunnel answers the release request with `reply`.
async fn spawn_github(acceptor: TlsAcceptor, reply: Reply) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let acceptor = acceptor.clone();
            let reply = reply.clone();
            tokio::spawn(async move {
                let _ = answer(stream, acceptor, &reply).await;
            });
        }
    });
    format!("http://{addr}")
}

async fn answer(stream: TcpStream, acceptor: TlsAcceptor, reply: &Reply) -> std::io::Result<()> {
    let mut stream = BufReader::new(stream);
    let mut line = String::new();
    loop {
        line.clear();
        if stream.read_line(&mut line).await? == 0 || line == "\r\n" {
            break;
        }
    }
    stream
        .get_mut()
        .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
        .await?;

    let tls = acceptor.accept(stream.into_inner()).await?;
    let mut tls = BufReader::new(tls);
    let mut request_line = String::new();
    tls.read_line(&mut request_line).await?;
    loop {
        line.clear();
        if tls.read_line(&mut line).await? == 0 || line == "\r\n" {
            break;
        }
    }
    let (status, headers, body) = if request_line.trim_end() == RELEASE_REQUEST {
        (reply.status, reply.headers, reply.body.as_str())
    } else {
        ("404 Not Found", "", r#"{"message":"Not Found"}"#)
    };
    let response = format!(
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\n{headers}content-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    tls.get_mut().write_all(response.as_bytes()).await?;
    tls.get_mut().shutdown().await
}

fn temp_dir(name: &str) -> PathBuf {
    common::temp_dir("update", name)
}

async fn keenable(args: &[&str], home: &Path, proxy: &str, ca_file: Option<&Path>) -> Output {
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_keenable"));
    // Inherited proxy and CA settings go first: Windows env names ignore
    // case, so removing `https_proxy` after setting `HTTPS_PROXY` would
    // remove the test's own proxy.
    for var in [
        "KEENABLE_CLIENT_MODEL",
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
    cmd.args(args)
        .env("KEENABLE_HOME", home)
        .env("AXOUPDATER_CONFIG_PATH", home.join("no-receipt"))
        .env("HTTPS_PROXY", proxy)
        .env("NO_COLOR", "1");
    if let Some(path) = ca_file {
        cmd.env("SSL_CERT_FILE", path);
    }
    tokio::time::timeout(std::time::Duration::from_secs(60), cmd.output())
        .await
        .expect("keenable update --check timed out")
        .unwrap()
}

/// A GitHub stand-in answering `status` / `body`, its CA file, and a home.
async fn setup(name: &str, status: &'static str, body: String) -> (String, PathBuf, PathBuf) {
    setup_reply(name, reply(status, body)).await
}

async fn setup_reply(name: &str, reply: Reply) -> (String, PathBuf, PathBuf) {
    let mitm = mitm(GITHUB_HOST);
    let proxy = spawn_github(mitm.acceptor, reply).await;
    let dir = temp_dir(name);
    let ca_file = dir.join("ca.pem");
    std::fs::write(&ca_file, &mitm.ca_pem).unwrap();
    (proxy, dir, ca_file)
}

/// The installer one-liner `--check` shows for an install it can't update.
fn update_command_for_other() -> &'static str {
    if cfg!(windows) {
        "powershell -c \"irm https://github.com/keenableai/keenable-cli/releases/latest/download/keenable-cli-installer.ps1 | iex\""
    } else {
        r#"sh -c 's=$(curl --proto "=https" --tlsv1.2 -LsSf https://github.com/keenableai/keenable-cli/releases/latest/download/keenable-cli-installer.sh) && printf %s "$s" | sh'"#
    }
}

fn release(tag: &str) -> String {
    format!(r#"{{"tag_name":"{tag}","name":"{tag}"}}"#)
}

fn describe(out: &Output) -> String {
    format!(
        "status: {}\nstdout: {}\nstderr: {}",
        out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

#[tokio::test]
async fn json_reports_a_newer_release_and_refreshes_the_cache() {
    let (proxy, home, ca) = setup("newer", "200 OK", release("v99.0.0")).await;
    let out = keenable(&["update", "--check", "--json"], &home, &proxy, Some(&ca)).await;
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));

    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(stdout.trim_end().lines().count(), 1, "one line: {stdout}");
    let v: Value = serde_json::from_str(&stdout).unwrap();
    let keys: Vec<&String> = v.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        [
            "current",
            "latest",
            "update_available",
            "install_method",
            "update_command"
        ]
    );
    assert_eq!(v["current"], CURRENT);
    assert_eq!(v["latest"], "99.0.0");
    assert_eq!(v["update_available"], true);
    // No receipt and not under a Homebrew prefix.
    assert_eq!(v["install_method"], "other");
    assert!(
        v["update_command"]
            .as_str()
            .unwrap()
            .contains("keenable-cli-installer"),
        "{v}"
    );
    assert!(out.stderr.is_empty(), "{}", describe(&out));

    // The notification check reuses the version instead of fetching again.
    let cache: Value = serde_json::from_str(
        &std::fs::read_to_string(home.join(".keenable").join(".update_check")).unwrap(),
    )
    .unwrap();
    assert_eq!(cache["latest_version"], "99.0.0");
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn human_report_when_up_to_date() {
    let tag = format!("v{CURRENT}");
    let (proxy, home, ca) = setup("current", "200 OK", release(&tag)).await;
    let out = keenable(&["update", "--check"], &home, &proxy, Some(&ca)).await;
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    assert!(out.stdout.is_empty(), "{}", describe(&out));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("keenable update --check"), "{stderr}");
    assert!(stderr.contains("up to date"), "{stderr}");
    assert!(stderr.contains("Installed with"), "{stderr}");
    // The update command is shown even when there is nothing to update,
    // whole on one line so it can be copied.
    let flat = stderr.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(flat.contains("Reinstall with"), "{stderr}");
    assert!(
        stderr
            .lines()
            .any(|l| l.trim() == update_command_for_other()),
        "{stderr}"
    );
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn human_report_names_the_reinstall_command() {
    let (proxy, home, ca) = setup("human-newer", "200 OK", release("v99.0.0")).await;
    let out = keenable(&["update", "--check"], &home, &proxy, Some(&ca)).await;
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let stderr = String::from_utf8_lossy(&out.stderr);
    let flat = stderr.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(flat.contains("v99.0.0"), "{stderr}");
    assert!(flat.contains("Reinstall with"), "{stderr}");
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn github_refusal_is_exit_7_with_a_json_error() {
    let body = r#"{"message":"API rate limit exceeded"}"#.to_string();
    let limited = Reply {
        status: "403 Forbidden",
        headers: "x-ratelimit-remaining: 0\r\n",
        body,
    };
    let (proxy, home, ca) = setup_reply("ratelimited", limited).await;
    let out = keenable(&["update", "--check", "--json"], &home, &proxy, Some(&ca)).await;
    assert_eq!(out.status.code(), Some(7), "{}", describe(&out));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(v["message"].as_str().unwrap().contains("HTTP 403"), "{v}");
    assert!(v["hint"].as_str().unwrap().contains("Retry later"), "{v}");
    assert!(
        String::from_utf8_lossy(&out.stderr).starts_with("error: "),
        "{}",
        describe(&out)
    );
    // A failed check leaves the cache alone.
    assert!(!home.join(".keenable").join(".update_check").exists());
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn a_release_without_a_tag_is_exit_7() {
    let (proxy, home, ca) = setup("notag", "200 OK", "{}".to_string()).await;
    let out = keenable(&["update", "--check"], &home, &proxy, Some(&ca)).await;
    assert_eq!(out.status.code(), Some(7), "{}", describe(&out));
    assert!(out.stdout.is_empty(), "{}", describe(&out));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("tag_name"),
        "{}",
        describe(&out)
    );
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn unreachable_proxy_is_exit_7_with_a_proxy_hint_for_github() {
    let home = temp_dir("noproxy");
    // Nothing listens on port 1.
    let out = keenable(
        &["update", "--check", "--json"],
        &home,
        "http://127.0.0.1:1",
        None,
    )
    .await;
    assert_eq!(out.status.code(), Some(7), "{}", describe(&out));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["error"], "Request failed");
    let hint = v["hint"].as_str().unwrap();
    assert!(hint.contains("HTTPS_PROXY"), "{hint}");
    assert!(hint.contains("api.github.com"), "{hint}");
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn json_needs_check() {
    let home = temp_dir("json-alone");
    let out = keenable(&["update", "--json"], &home, "http://127.0.0.1:1", None).await;
    assert_eq!(out.status.code(), Some(2), "{}", describe(&out));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("--check"),
        "{}",
        describe(&out)
    );
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn only_a_real_rate_limit_is_called_one() {
    for (name, reply, rate_limited) in [
        (
            "403-plain",
            reply("403 Forbidden", r#"{"message":"Forbidden"}"#.into()),
            false,
        ),
        (
            "429",
            reply("429 Too Many Requests", r#"{"message":"slow down"}"#.into()),
            true,
        ),
        (
            "404",
            reply("404 Not Found", r#"{"message":"Not Found"}"#.into()),
            false,
        ),
    ] {
        let (proxy, home, ca) = setup_reply(name, reply).await;
        let out = keenable(&["update", "--check", "--json"], &home, &proxy, Some(&ca)).await;
        assert_eq!(out.status.code(), Some(7), "{name}: {}", describe(&out));
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        let hint = v["hint"].as_str().unwrap();
        assert_eq!(
            hint.contains("limits how often"),
            rate_limited,
            "{name}: {hint}"
        );
        std::fs::remove_dir_all(&home).ok();
    }
}

#[tokio::test]
async fn a_tag_that_is_not_a_version_is_exit_7_and_keeps_the_cache() {
    for (name, tag) in [
        ("tag-v", "v"),
        ("tag-nightly", "nightly"),
        ("tag-blank", " "),
    ] {
        let (proxy, home, ca) = setup(name, "200 OK", release(tag)).await;
        let cache = home.join(".keenable").join(".update_check");
        std::fs::create_dir_all(cache.parent().unwrap()).unwrap();
        let before = r#"{"last_check":1,"latest_version":"0.1.0"}"#;
        std::fs::write(&cache, before).unwrap();
        let out = keenable(&["update", "--check", "--json"], &home, &proxy, Some(&ca)).await;
        assert_eq!(out.status.code(), Some(7), "{name}: {}", describe(&out));
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert!(
            v["message"].as_str().unwrap().contains("not a version"),
            "{name}: {v}"
        );
        assert_eq!(std::fs::read_to_string(&cache).unwrap(), before, "{name}");
        std::fs::remove_dir_all(&home).ok();
    }
}

#[tokio::test]
async fn verbose_check_ignores_the_keenable_api_url() {
    let (proxy, home, ca) = setup("verbose", "200 OK", release("v99.0.0")).await;
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_keenable"));
    for var in [
        "KEENABLE_CLIENT_MODEL",
        "HTTPS_PROXY",
        "https_proxy",
        "NO_PROXY",
        "no_proxy",
        "SSL_CERT_DIR",
    ] {
        cmd.env_remove(var);
    }
    cmd.args(["-v", "update", "--check", "--json"])
        .env("KEENABLE_HOME", &home)
        .env("AXOUPDATER_CONFIG_PATH", home.join("no-receipt"))
        .env("HTTPS_PROXY", &proxy)
        .env("SSL_CERT_FILE", &ca)
        .env("KEENABLE_API_URL", "not-a-url")
        .env("NO_COLOR", "1");
    let out = tokio::time::timeout(std::time::Duration::from_secs(60), cmd.output())
        .await
        .expect("timed out")
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["latest"], "99.0.0");
    // The proxy reported is the one used for GitHub.
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains(&format!("Proxy: {proxy}")), "{stderr}");
    std::fs::remove_dir_all(&home).ok();
}
