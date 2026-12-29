//! The CLI must work behind a TLS-intercepting proxy whose CA is supplied via
//! `SSL_CERT_FILE` (keenableai/keenable-cli#70).
//!
//! Each test runs the real binary with `HTTPS_PROXY` pointing at a local
//! proxy that answers `CONNECT`, terminates TLS with a certificate for the API
//! host signed by a throwaway CA, and returns a canned search response. No
//! request leaves the machine.

mod common;

use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::{Arc, Mutex};

use common::{mitm, seed_update_cache};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;

const API_HOST: &str = "api.keenable.ai";
const CANNED_RESULT_URL: &str = "https://intercepted.example/ok";

/// CONNECT targets the proxy has seen, e.g. `api.github.com:443`.
type Tunnels = Arc<Mutex<Vec<String>>>;

/// Requests seen inside the tunnels: the request line's method and path,
/// and the `X-API-Key` header if one was sent.
type Requests = Arc<Mutex<Vec<(String, Option<String>)>>>;

/// Serve CONNECT tunnels forever; each one gets the MITM certificate and a
/// canned JSON response. Returns the proxy URL and the tunnels it opened.
async fn spawn_proxy(acceptor: TlsAcceptor) -> (String, Tunnels) {
    let (url, tunnels, _) = spawn_proxy_with(acceptor, false).await;
    (url, tunnels)
}

/// Like `spawn_proxy`, but also returns the requests it answered; with
/// `reject_keys`, every request carrying an `X-API-Key` gets a 401 (a
/// revoked key), keyless ones the canned search answer.
async fn spawn_proxy_with(acceptor: TlsAcceptor, reject_keys: bool) -> (String, Tunnels, Requests) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let tunnels = Tunnels::default();
    let requests = Requests::default();
    let (seen, logged) = (tunnels.clone(), requests.clone());
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let acceptor = acceptor.clone();
            let (seen, logged) = (seen.clone(), logged.clone());
            tokio::spawn(async move {
                let _ = handle_tunnel(stream, acceptor, seen, logged, reject_keys).await;
            });
        }
    });
    (format!("http://{addr}"), tunnels, requests)
}

async fn handle_tunnel(
    stream: TcpStream,
    acceptor: TlsAcceptor,
    seen: Tunnels,
    logged: Requests,
    reject_keys: bool,
) -> std::io::Result<()> {
    let mut stream = BufReader::new(stream);
    // CONNECT request head; record the target from the request line.
    let mut line = String::new();
    loop {
        line.clear();
        if stream.read_line(&mut line).await? == 0 || line == "\r\n" {
            break;
        }
        if let Some(target) = line.strip_prefix("CONNECT ") {
            let target = target.split_whitespace().next().unwrap_or_default();
            seen.lock().unwrap().push(target.to_string());
        }
    }
    stream
        .get_mut()
        .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
        .await?;

    let tls = acceptor.accept(stream.into_inner()).await?;
    let mut tls = BufReader::new(tls);
    let mut content_length = 0usize;
    let (mut request_line, mut api_key) = (None, None);
    loop {
        line.clear();
        if tls.read_line(&mut line).await? == 0 || line == "\r\n" {
            break;
        }
        if request_line.is_none() {
            let mut parts = line.split_whitespace();
            request_line = Some(format!(
                "{} {}",
                parts.next().unwrap_or_default(),
                parts.next().unwrap_or_default()
            ));
            continue;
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
    tls.read_exact(&mut body).await?;

    let rejected = reject_keys && api_key.is_some();
    logged
        .lock()
        .unwrap()
        .push((request_line.unwrap_or_default(), api_key));
    let (status, payload) = if rejected {
        // Echoes the key, as a careless gateway might: the CLI must mask it.
        let key = logged.lock().unwrap().last().and_then(|(_, k)| k.clone());
        (
            "401 Unauthorized",
            format!(
                r#"{{"error":"Authentication failed","message":"Invalid API key {}"}}"#,
                key.unwrap_or_default()
            ),
        )
    } else {
        (
            "200 OK",
            format!(r#"{{"results":[{{"url":"{CANNED_RESULT_URL}","title":"ok"}}]}}"#),
        )
    };
    let response = format!(
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
        payload.len(),
        payload
    );
    tls.get_mut().write_all(response.as_bytes()).await?;
    tls.get_mut().shutdown().await
}

fn temp_dir(name: &str) -> PathBuf {
    common::temp_dir("tls", name)
}

/// Run `keenable search` through the proxy. A key in `KEENABLE_API_KEY`
/// takes the direct path, so no background daemon outlives the test.
/// `extra` args are appended (`-p` also runs the GitHub update check).
async fn search_via_proxy(
    proxy: &str,
    home: &Path,
    ssl_cert_file: Option<&Path>,
    extra: &[&str],
) -> Output {
    let mut args = vec!["search", "intercepted"];
    args.extend_from_slice(extra);
    let mut cmd = proxy_command(proxy, home, ssl_cert_file, &args);
    cmd.env("KEENABLE_API_KEY", "keen_test");
    run(cmd).await
}

/// Run `keenable <args>` with `HTTPS_PROXY` pointing at `proxy`.
async fn keenable_via_proxy(
    proxy: &str,
    home: &Path,
    ssl_cert_file: Option<&Path>,
    args: &[&str],
) -> Output {
    run(proxy_command(proxy, home, ssl_cert_file, args)).await
}

/// `keenable <args>` with `HTTPS_PROXY` pointing at `proxy`, and no key,
/// API URL or other proxy from the caller's environment.
fn proxy_command(
    proxy: &str,
    home: &Path,
    ssl_cert_file: Option<&Path>,
    args: &[&str],
) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_keenable"));
    cmd.args(args)
        .stdin(std::process::Stdio::null())
        .env("KEENABLE_HOME", home)
        .env("HTTPS_PROXY", proxy)
        .env("KEENABLE_APP_TITLE", "keenable-cli-test");
    for var in [
        "KEENABLE_CLIENT_MODEL",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "all_proxy",
        "NO_PROXY",
        "no_proxy",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        "KEENABLE_API_KEY",
        // An override would route around the MITM proxy's host.
        "KEENABLE_API_URL",
    ] {
        cmd.env_remove(var);
    }
    if let Some(path) = ssl_cert_file {
        cmd.env("SSL_CERT_FILE", path);
    }
    cmd
}

async fn run(mut cmd: tokio::process::Command) -> Output {
    tokio::time::timeout(std::time::Duration::from_secs(60), cmd.output())
        .await
        .expect("keenable timed out")
        .unwrap()
}

#[tokio::test]
async fn trusts_proxy_ca_from_ssl_cert_file() {
    let mitm = mitm(API_HOST);
    let (proxy, _) = spawn_proxy(mitm.acceptor).await;
    let dir = temp_dir("trusted");
    let ca_file = dir.join("proxy-ca.pem");
    std::fs::write(&ca_file, &mitm.ca_pem).unwrap();

    let out = search_via_proxy(&proxy, &dir, Some(&ca_file), &[]).await;
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && stdout.contains(CANNED_RESULT_URL),
        "expected the intercepted response\nstatus: {}\nstdout: {}\nstderr: {}",
        out.status,
        stdout,
        String::from_utf8_lossy(&out.stderr)
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn rejects_proxy_ca_that_is_not_trusted() {
    let mitm = mitm(API_HOST);
    let (proxy, _) = spawn_proxy(mitm.acceptor).await;
    let dir = temp_dir("untrusted");

    // A valid bundle holding some other CA keeps the test independent of the
    // host's trust store (SSL_CERT_FILE replaces it); only the bundled roots
    // and that unrelated CA remain, and neither signed the proxy's cert.
    let other_ca = dir.join("other-ca.pem");
    std::fs::write(&other_ca, self::mitm(API_HOST).ca_pem).unwrap();

    let out = search_via_proxy(&proxy, &dir, Some(&other_ca), &[]).await;
    let stdout = String::from_utf8_lossy(&out.stdout);
    // 7: a transport failure (here TLS trust), distinct from API errors.
    assert_eq!(out.status.code(), Some(7), "stdout: {stdout}");
    assert!(stdout.contains("Request failed"), "stdout: {stdout}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("Request failed"), "stderr: {stderr}");
    assert!(stdout.contains("SSL_CERT_FILE"), "hint: {stdout}");
    assert!(!stdout.contains(CANNED_RESULT_URL), "stdout: {stdout}");
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn corrupt_ssl_cert_file_is_a_clear_error() {
    let mitm = mitm(API_HOST);
    let (proxy, tunnels) = spawn_proxy(mitm.acceptor).await;
    let dir = temp_dir("corrupt");

    // A PEM block that is not a certificate. The CLI must name the file and
    // stop (exit 1) instead of panicking or quietly ignoring it, and send
    // nothing: not the request, and not the update check (`-p`).
    let corrupt = dir.join("corrupt.pem");
    std::fs::write(
        &corrupt,
        "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n",
    )
    .unwrap();

    let out = search_via_proxy(&proxy, &dir, Some(&corrupt), &[]).await;
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(
        out.status.code(),
        Some(1),
        "stdout: {stdout}\nstderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.contains("Invalid SSL_CERT_FILE"), "stdout: {stdout}");

    let out = search_via_proxy(&proxy, &dir, Some(&corrupt), &["-p"]).await;
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("Invalid SSL_CERT_FILE"),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let tunnels = tunnels.lock().unwrap().clone();
    assert!(tunnels.is_empty(), "{tunnels:?}");
    std::fs::remove_dir_all(&dir).ok();
}

/// `configure-mcp --verify` searches the production API (here: the MITM
/// proxy's canned answer for api.keenable.ai), whatever else it does.
#[tokio::test]
async fn configure_mcp_verify_searches_production() {
    let mitm = mitm(API_HOST);
    let (proxy, tunnels) = spawn_proxy(mitm.acceptor).await;
    let dir = temp_dir("verify-ok");
    seed_update_cache(&dir);
    let ca_file = dir.join("proxy-ca.pem");
    std::fs::write(&ca_file, &mitm.ca_pem).unwrap();
    std::fs::create_dir_all(dir.join(".cursor")).unwrap();

    // Alone: verifies without configuring anything.
    let out =
        keenable_via_proxy(&proxy, &dir, Some(&ca_file), &["configure-mcp", "--verify"]).await;
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "stderr: {stderr}");
    assert!(stderr.contains("Verify: search ok ("), "stderr: {stderr}");
    assert!(stderr.contains(" ms)"), "stderr: {stderr}");
    assert!(!dir.join(".cursor/mcp.json").exists(), "nothing configured");
    assert_eq!(
        tunnels.lock().unwrap().as_slice(),
        [format!("{API_HOST}:443")],
        "one request, to production"
    );

    // With a client flag: configures, then verifies.
    let out = keenable_via_proxy(
        &proxy,
        &dir,
        Some(&ca_file),
        &["configure-mcp", "--cursor", "--yes", "--verify"],
    )
    .await;
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "stderr: {stderr}");
    assert!(
        stderr.contains("Configuration complete"),
        "stderr: {stderr}"
    );
    assert!(stderr.contains("Verify: search ok"), "stderr: {stderr}");
    assert!(dir.join(".cursor/mcp.json").exists());
    std::fs::remove_dir_all(&dir).ok();
}

/// A failed verify search makes configure-mcp exit 1, after configuring.
#[tokio::test]
async fn configure_mcp_verify_failure_exits_1() {
    let mitm = mitm(API_HOST);
    let (proxy, _) = spawn_proxy(mitm.acceptor).await;
    let dir = temp_dir("verify-fail");
    seed_update_cache(&dir);
    // Trust only an unrelated CA: the proxy's certificate is rejected.
    let other_ca = dir.join("other-ca.pem");
    std::fs::write(&other_ca, self::mitm(API_HOST).ca_pem).unwrap();
    std::fs::create_dir_all(dir.join(".cursor")).unwrap();

    let out = keenable_via_proxy(
        &proxy,
        &dir,
        Some(&other_ca),
        &["configure-mcp", "--cursor", "--yes", "--verify"],
    )
    .await;
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "stderr: {stderr}");
    assert!(
        stderr.contains("Configuration complete"),
        "stderr: {stderr}"
    );
    assert!(stderr.contains("Verify: search failed"), "stderr: {stderr}");
    assert!(stderr.contains("SSL_CERT_FILE"), "hint: {stderr}");
    assert!(
        dir.join(".cursor/mcp.json").exists(),
        "configured before verifying"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// `configure-mcp --verify` alone writes nothing, so clients configured
/// earlier still send the stored key: when the server rejects it, verify
/// searches with that key and fails (exit 1, `keenable login`) instead of
/// passing with a keyless search.
#[tokio::test]
async fn configure_mcp_verify_alone_fails_on_a_rejected_stored_key() {
    let mitm = mitm(API_HOST);
    let (proxy, _, requests) = spawn_proxy_with(mitm.acceptor, true).await;
    let dir = temp_dir("verify-revoked");
    seed_update_cache(&dir);
    let ca_file = dir.join("proxy-ca.pem");
    std::fs::write(&ca_file, &mitm.ca_pem).unwrap();
    std::fs::write(
        dir.join(".keenable/config.json"),
        r#"{"api_key":"keen_revoked"}"#,
    )
    .unwrap();

    let out =
        keenable_via_proxy(&proxy, &dir, Some(&ca_file), &["configure-mcp", "--verify"]).await;
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "stderr: {stderr}");
    assert!(
        stderr.contains("Stored API key is invalid"),
        "stderr: {stderr}"
    );
    assert!(stderr.contains("Verify: search failed"), "stderr: {stderr}");
    assert!(!stderr.contains("Verify: search ok"), "stderr: {stderr}");
    assert!(stderr.contains("keenable login"), "hint: {stderr}");
    let requests = requests.lock().unwrap().clone();
    assert_eq!(
        requests.last(),
        Some(&(
            "POST /v1/search".to_string(),
            Some("keen_revoked".to_string())
        )),
        "verify searched with the stored key: {requests:?}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// `configure-mcp --verify` alone verifies what each configured client
/// sends, not the CLI's own key: here Cursor holds a key the server rejects
/// (in a lowercase header) and Devin Desktop is keyless, with no key stored.
/// Each key is verified once, labeled with its clients, and the rejected
/// one fails, with the key masked in the server's echo of it. Windsurf's
/// entry points at another server: its key is never sent to production.
#[tokio::test]
async fn configure_mcp_verify_alone_checks_each_clients_key() {
    let mitm = mitm(API_HOST);
    let (proxy, _, requests) = spawn_proxy_with(mitm.acceptor, true).await;
    let dir = temp_dir("verify-clients");
    seed_update_cache(&dir);
    let ca_file = dir.join("proxy-ca.pem");
    std::fs::write(&ca_file, &mitm.ca_pem).unwrap();
    std::fs::create_dir_all(dir.join(".cursor")).unwrap();
    std::fs::write(
        dir.join(".cursor/mcp.json"),
        r#"{"mcpServers":{"keenable":{"url":"https://api.keenable.ai/mcp","headers":{"x-api-key":"keen_client_revoked"}}}}"#,
    )
    .unwrap();
    std::fs::create_dir_all(dir.join(".config/devin")).unwrap();
    std::fs::write(
        dir.join(".config/devin/mcp_config.json"),
        r#"{"mcpServers":{"keenable":{"url":"https://api.keenable.ai/mcp-public"}}}"#,
    )
    .unwrap();
    std::fs::create_dir_all(dir.join(".codeium/windsurf")).unwrap();
    std::fs::write(
        dir.join(".codeium/windsurf/mcp_config.json"),
        r#"{"mcpServers":{"keenable":{"serverUrl":"https://staging.example/mcp","headers":{"X-API-Key":"keen_staging_key"}}}}"#,
    )
    .unwrap();

    let out =
        keenable_via_proxy(&proxy, &dir, Some(&ca_file), &["configure-mcp", "--verify"]).await;
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "stderr: {stderr}");
    assert!(
        stderr.contains("Verify (Cursor): search failed"),
        "stderr: {stderr}"
    );
    assert!(
        stderr.contains("Verify (Devin Desktop): search ok"),
        "stderr: {stderr}"
    );
    assert!(
        stderr.contains("Verify: not checked: Windsurf"),
        "stderr: {stderr}"
    );
    assert!(stderr.contains("Invalid API key"), "stderr: {stderr}");
    assert!(!stderr.contains("keen_client_revoked"), "stderr: {stderr}");
    assert!(
        requests
            .lock()
            .unwrap()
            .iter()
            .all(|(_, key)| key.as_deref() != Some("keen_staging_key")),
        "the staging key never reaches production"
    );
    let searches: Vec<_> = requests
        .lock()
        .unwrap()
        .iter()
        .filter(|(line, _)| line.starts_with("POST /v1/search"))
        .cloned()
        .collect();
    assert_eq!(
        searches,
        [
            (
                "POST /v1/search".to_string(),
                Some("keen_client_revoked".to_string())
            ),
            ("POST /v1/search/public".to_string(), None),
        ],
        "one search per client key"
    );
    std::fs::remove_dir_all(&dir).ok();
}
