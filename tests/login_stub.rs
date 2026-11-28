//! `keenable login` end to end: the built binary against a loopback stub of
//! the auth API. Covers the device flow (code, polling, legacy grant,
//! denial, server errors, a non-web sign-in link) and the `--api-key` paths
//! the API decides (invalid, unreachable, stdin). No request leaves the
//! machine.
//!
//! The device-flow tests that reach the browser step run on Linux only: the
//! child gets an empty PATH there, so no opener (xdg-open, ...) is found and
//! no browser starts. macOS opens links without PATH.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::process::Output;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

/// One request the stub received.
#[derive(Clone, Debug)]
struct Seen {
    route: String,
    // Read only by the Linux-only device-flow tests.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    body: Option<Value>,
}

/// Answers by `"METHOD /path"`, served in order; the last one repeats.
type Routes = HashMap<&'static str, VecDeque<(u16, Value)>>;

struct Stub {
    base: String,
    log: Arc<Mutex<Vec<Seen>>>,
}

impl Stub {
    async fn start(routes: Vec<(&'static str, Vec<(u16, Value)>)>) -> Self {
        let routes: Routes = routes
            .into_iter()
            .map(|(route, answers)| (route, answers.into()))
            .collect();
        let routes = Arc::new(Mutex::new(routes));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let log = Arc::new(Mutex::new(Vec::new()));
        let seen = log.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (seen, routes) = (seen.clone(), routes.clone());
                tokio::spawn(async move {
                    let _ = serve(stream, seen, routes).await;
                });
            }
        });
        Stub {
            base: format!("http://127.0.0.1:{port}"),
            log,
        }
    }

    fn seen(&self, route: &str) -> Vec<Seen> {
        self.log
            .lock()
            .unwrap()
            .iter()
            .filter(|s| s.route == route)
            .cloned()
            .collect()
    }
}

async fn serve(
    stream: TcpStream,
    seen: Arc<Mutex<Vec<Seen>>>,
    routes: Arc<Mutex<Routes>>,
) -> std::io::Result<()> {
    let mut stream = BufReader::new(stream);
    let mut line = String::new();
    stream.read_line(&mut line).await?;
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let path = parts.next().unwrap_or_default().to_string();
    let mut len = 0usize;
    loop {
        line.clear();
        if stream.read_line(&mut line).await? == 0 || line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("content-length")
        {
            len = value.trim().parse().unwrap_or(0);
        }
    }
    let mut raw = vec![0; len];
    stream.read_exact(&mut raw).await?;

    let route = format!("{method} {}", path.split('?').next().unwrap_or_default());
    let (status, payload) = {
        let mut routes = routes.lock().unwrap();
        match routes.get_mut(route.as_str()) {
            Some(answers) if answers.len() > 1 => answers.pop_front().unwrap(),
            Some(answers) if !answers.is_empty() => answers[0].clone(),
            _ => (404, json!({"error": "Not found"})),
        }
    };
    seen.lock().unwrap().push(Seen {
        route,
        body: serde_json::from_slice(&raw).ok(),
    });
    let payload = payload.to_string();
    let response = format!(
        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{payload}",
        payload.len()
    );
    stream.get_mut().write_all(response.as_bytes()).await?;
    stream.get_mut().shutdown().await
}

/// A fresh `KEENABLE_HOME` (plus an empty dir to use as PATH), removed when
/// dropped.
struct Home(PathBuf);

impl Home {
    fn new(name: &str) -> Self {
        // The counter keeps parallel tests apart; pid and time keep runs apart.
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "kn-login-{name}-{}-{nanos}-{n}",
            std::process::id()
        ));
        std::fs::create_dir(&dir).unwrap();
        std::fs::create_dir(dir.join("empty-path")).unwrap();
        // A fresh update-check cache, so login never asks GitHub for a release.
        std::fs::create_dir(dir.join(".keenable")).unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        std::fs::write(
            dir.join(".keenable/.update_check"),
            json!({"last_check": now, "latest_version": "0.0.0"}).to_string(),
        )
        .unwrap();
        Home(dir)
    }

    fn config(&self) -> Value {
        std::fs::read_to_string(self.0.join(".keenable/config.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or(Value::Null)
    }

    fn saved_key(&self, base: &str) -> Option<String> {
        self.config()["api_keys"][base].as_str().map(String::from)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn keenable(home: &Home, api_url: &str, args: &[&str], stdin: &str) -> Output {
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_keenable"));
    cmd.args(args)
        .env("KEENABLE_HOME", &home.0)
        .env("KEENABLE_API_URL", api_url)
        .env("KEENABLE_APP_TITLE", "keenable-cli-test")
        .env("NO_COLOR", "1")
        // The stub is on loopback: bypass any proxy, including the macOS and
        // Windows system proxy the system-proxy feature reads.
        .env("NO_PROXY", "127.0.0.1,localhost")
        .env("no_proxy", "127.0.0.1,localhost")
        // No browser opener can be found.
        .env("PATH", home.0.join("empty-path"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        // A hung login must not outlive the test that timed out on it.
        .kill_on_drop(true);
    for var in [
        "KEENABLE_API_KEY",
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "all_proxy",
        "BROWSER",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        // Forces colour even with NO_COLOR set.
        "CLICOLOR_FORCE",
    ] {
        cmd.env_remove(var);
    }
    let mut child = cmd.spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    input.write_all(stdin.as_bytes()).await.unwrap();
    drop(input);
    tokio::time::timeout(std::time::Duration::from_secs(60), child.wait_with_output())
        .await
        .expect("keenable timed out")
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    // Undo the terminal word-wrap of ui:: messages.
    String::from_utf8_lossy(bytes)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

const CODE: &str = "POST /v1/auth/agent/code";
const TOKEN: &str = "POST /v1/auth/agent/token";
const USER: &str = "GET /v1/auth/user";

fn code(link: &str) -> (u16, Value) {
    (
        200,
        json!({
            "device_code": "dev_1",
            "user_code": "ABCD-1234",
            "verification_uri": link,
            "expires_in": 30,
            "interval": 1
        }),
    )
}

#[cfg(target_os = "linux")]
fn pending() -> (u16, Value) {
    (400, json!({"error": "authorization_pending"}))
}

fn approved() -> (u16, Value) {
    (200, json!({"api_key": "keen_new"}))
}

// ── Device flow ─────────────────────────────────────────────────────

#[cfg(target_os = "linux")]
#[tokio::test]
async fn device_flow_saves_the_approved_key() {
    let stub = Stub::start(vec![
        (CODE, vec![code("https://127.0.0.1/verify")]),
        (TOKEN, vec![pending(), approved()]),
    ])
    .await;
    let home = Home::new("device");
    let out = keenable(&home, &stub.base, &["login"], "").await;
    let stderr = text(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(stderr.contains("Logged in"), "{stderr}");
    assert!(stderr.contains("enter code ABCD-1234"), "{stderr}");
    assert_eq!(home.saved_key(&stub.base).as_deref(), Some("keen_new"));

    let code_req = &stub.seen(CODE)[0];
    let label = code_req.body.as_ref().unwrap()["label"].as_str().unwrap();
    assert!(label.ends_with("-cli"), "{label}");
    let polls = stub.seen(TOKEN);
    assert_eq!(polls.len(), 2, "{polls:?}");
    for poll in &polls {
        let body = poll.body.as_ref().unwrap();
        assert_eq!(body["device_code"], "dev_1");
        assert_eq!(
            body["grant_type"],
            "urn:ietf:params:oauth:grant-type:device_code"
        );
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn device_flow_falls_back_to_the_legacy_grant_once() {
    let stub = Stub::start(vec![
        (CODE, vec![code("https://127.0.0.1/verify")]),
        (
            TOKEN,
            vec![
                (400, json!({"error": "unsupported_grant_type"})),
                approved(),
            ],
        ),
    ])
    .await;
    let home = Home::new("legacy");
    let out = keenable(&home, &stub.base, &["login"], "").await;
    assert!(out.status.success(), "{}", text(&out.stderr));

    let polls = stub.seen(TOKEN);
    assert_eq!(polls.len(), 2, "{polls:?}");
    let legacy = polls[1].body.as_ref().unwrap();
    assert_eq!(legacy["agent_code"], "dev_1");
    assert_eq!(
        legacy["grant_type"],
        "urn:ietf:params:oauth:grant-type:agent_code"
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn device_flow_stops_on_a_second_grant_rejection() {
    let stub = Stub::start(vec![
        (CODE, vec![code("https://127.0.0.1/verify")]),
        (
            TOKEN,
            vec![
                (400, json!({"error": "unsupported_grant_type"})),
                (
                    400,
                    json!({"error": "unsupported_grant_type", "error_description": "Upgrade the CLI."}),
                ),
            ],
        ),
    ])
    .await;
    let home = Home::new("rejected");
    let out = keenable(&home, &stub.base, &["login"], "").await;
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr).contains("the server rejected the login request. Upgrade the CLI."),
        "{}",
        text(&out.stderr)
    );
    assert_eq!(stub.seen(TOKEN).len(), 2);
    assert_eq!(home.saved_key(&stub.base), None);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn denied_login_saves_nothing() {
    let stub = Stub::start(vec![
        (CODE, vec![code("https://127.0.0.1/verify")]),
        (TOKEN, vec![(400, json!({"error": "access_denied"}))]),
    ])
    .await;
    let home = Home::new("denied");
    let out = keenable(&home, &stub.base, &["login"], "").await;
    let stderr = text(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("Authorization was denied."), "{stderr}");
    assert!(stderr.contains("keenable login --api-key -"), "{stderr}");
    assert_eq!(home.saved_key(&stub.base), None);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_backend_that_keeps_failing_ends_login() {
    let broken = (500, json!({"error": "server_error", "message": "db down"}));
    let stub = Stub::start(vec![
        (CODE, vec![code("https://127.0.0.1/verify")]),
        (TOKEN, vec![broken]),
    ])
    .await;
    let home = Home::new("broken");
    let out = keenable(&home, &stub.base, &["login"], "").await;
    let stderr = text(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("Authorization error: server_error. db down"),
        "{stderr}"
    );
    // The first failure plus MAX_SERVER_ERROR_RETRIES (3).
    assert_eq!(stub.seen(TOKEN).len(), 4);
}

#[tokio::test]
async fn a_sign_in_link_that_is_not_a_web_page_is_refused() {
    let stub = Stub::start(vec![
        (CODE, vec![code("file:///etc/passwd")]),
        (TOKEN, vec![approved()]),
    ])
    .await;
    let home = Home::new("file-link");
    let out = keenable(&home, &stub.base, &["login"], "").await;
    let stderr = text(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("not a web page"), "{stderr}");
    assert!(stub.seen(TOKEN).is_empty());
    assert_eq!(home.saved_key(&stub.base), None);
}

#[tokio::test]
async fn a_failed_code_request_shows_the_servers_reason() {
    let stub = Stub::start(vec![(
        CODE,
        vec![(
            503,
            json!({"error_description": "Login is paused.", "fix": "Try again later."}),
        )],
    )])
    .await;
    let home = Home::new("code-503");
    let out = keenable(&home, &stub.base, &["login"], "").await;
    let stderr = text(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("Failed to start login: HTTP 503"),
        "{stderr}"
    );
    assert!(
        stderr.contains("Login is paused. Try again later."),
        "{stderr}"
    );
}

#[tokio::test]
async fn a_code_response_without_a_user_code_fails() {
    let stub = Stub::start(vec![(
        CODE,
        vec![(
            200,
            json!({"device_code": "dev_1", "verification_uri": "https://127.0.0.1/v"}),
        )],
    )])
    .await;
    let home = Home::new("no-user-code");
    let out = keenable(&home, &stub.base, &["login"], "").await;
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr).contains("Missing user_code"),
        "{}",
        text(&out.stderr)
    );
}

// ── --api-key ───────────────────────────────────────────────────────

#[tokio::test]
async fn an_invalid_key_is_not_saved() {
    let stub = Stub::start(vec![(USER, vec![(401, json!({"error": "Unauthorized"}))])]).await;
    let home = Home::new("invalid");
    let out = keenable(&home, &stub.base, &["login", "--api-key", "keen_bad"], "").await;
    let stderr = text(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("API key is invalid — not saved"),
        "{stderr}"
    );
    assert_eq!(home.saved_key(&stub.base), None);
}

#[tokio::test]
async fn a_key_is_saved_when_the_server_is_unreachable() {
    // Keep the port: accept and drop every connection, so no other test's
    // server can answer in its place.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            drop(stream);
        }
    });
    let home = Home::new("unreachable");
    let out = keenable(&home, &base, &["login", "--api-key", "keen_maybe"], "").await;
    let stderr = text(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(
        stderr.contains("Could not verify API key (network error) — saving anyway"),
        "{stderr}"
    );
    assert_eq!(home.saved_key(&base).as_deref(), Some("keen_maybe"));
}

#[tokio::test]
async fn a_key_piped_on_stdin_is_saved() {
    let stub = Stub::start(vec![(USER, vec![(200, json!({"id": "u_1"}))])]).await;
    let home = Home::new("stdin");
    let out = keenable(
        &home,
        &stub.base,
        &["login", "--api-key", "-"],
        "\n  keen_piped  \nignored\n",
    )
    .await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(home.saved_key(&stub.base).as_deref(), Some("keen_piped"));
}

#[tokio::test]
async fn empty_stdin_saves_nothing() {
    let stub = Stub::start(vec![(USER, vec![(200, json!({"id": "u_1"}))])]).await;
    let home = Home::new("stdin-empty");
    let out = keenable(&home, &stub.base, &["login", "--api-key", "-"], "\n \n").await;
    let stderr = text(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("No API key on stdin"), "{stderr}");
    assert!(stub.seen(USER).is_empty());
    assert_eq!(home.saved_key(&stub.base), None);
}
