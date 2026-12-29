//! `keenable login` end to end: the built binary against a loopback stub of
//! the auth API. Covers the device flow (code, polling, legacy grant,
//! denial, server errors, a non-web sign-in link), the two-step agent login
//! (`--non-interactive`, then `--complete <DEVICE_CODE>`) and the
//! `--api-key` paths the API decides (invalid, unreachable, stdin). No
//! request leaves the machine.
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
    // A JSON string is sent as a plain-text body, to stand for a server that
    // answers without JSON.
    let (payload, kind) = match payload.as_str() {
        Some(text) => (text.to_string(), "text/plain"),
        None => (payload.to_string(), "application/json"),
    };
    let response = format!(
        "HTTP/1.1 {status} X\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{payload}",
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
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("kn-login-{name}-{}-{nanos}", std::process::id()));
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

    fn pending_login_file(&self) -> PathBuf {
        self.0.join(".keenable/pending-login.json")
    }

    /// What step 1 saved for step 2; null when no login waits.
    fn pending(&self) -> Value {
        std::fs::read_to_string(self.pending_login_file())
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or(Value::Null)
    }

    /// The device code step 1 saved for step 2, if one is waiting.
    fn pending_code(&self) -> Option<String> {
        self.pending()["device_code"].as_str().map(String::from)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn keenable(home: &Home, api_url: &str, args: &[&str], stdin: &str) -> Output {
    keenable_with_env(home, api_url, args, stdin, &[]).await
}

/// `keenable` with extra environment variables set.
async fn keenable_with_env(
    home: &Home,
    api_url: &str,
    args: &[&str],
    stdin: &str,
    envs: &[(&str, &str)],
) -> Output {
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_keenable"));
    cmd.args(args)
        .env("KEENABLE_HOME", &home.0)
        .env("KEENABLE_API_URL", api_url)
        .env("KEENABLE_APP_TITLE", "keenable-cli-test")
        .env("NO_COLOR", "1")
        // No browser opener can be found.
        .env("PATH", home.0.join("empty-path"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        // A hung login must not outlive the test that timed out on it.
        .kill_on_drop(true);
    for var in [
        "KEENABLE_CLIENT_MODEL",
        "KEENABLE_API_KEY",
        "KEENABLE_YES",
        "KEENABLE_NON_INTERACTIVE",
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "all_proxy",
        "BROWSER",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
    ] {
        cmd.env_remove(var);
    }
    cmd.envs(envs.iter().copied());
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

/// An `xdg-open` that waits for the browser it started must hold up neither
/// the link and code nor the polling.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_blocking_browser_opener_does_not_hold_up_the_login() {
    use std::os::unix::fs::PermissionsExt;
    let stub = Stub::start(vec![
        (CODE, vec![code("https://127.0.0.1/verify")]),
        (TOKEN, vec![approved()]),
    ])
    .await;
    let home = Home::new("blocking-opener");
    let bin = home.0.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let opener = bin.join("xdg-open");
    std::fs::write(&opener, "#!/bin/sh\nexec /bin/sleep 30\n").unwrap();
    std::fs::set_permissions(&opener, std::fs::Permissions::from_mode(0o755)).unwrap();

    let started = std::time::Instant::now();
    let path = [("PATH", bin.to_str().unwrap())];
    let out = keenable_with_env(&home, &stub.base, &["login"], "", &path).await;
    let stderr = text(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
    let shown = stderr.find("enter code ABCD-1234").expect("the code");
    let opened = stderr.find("in your browser").expect("the browser step");
    assert!(shown < opened, "{stderr}");
    assert_eq!(home.saved_key(&stub.base).as_deref(), Some("keen_new"));
}

#[tokio::test]
async fn a_refused_code_is_fixed_with_a_command_not_a_rest_call() {
    let refused = json!({
        "error": "expired_or_used",
        "error_description": "The code was already used.",
        "type": "invalid_request_error",
        "fix": "Request a new code with POST /v1/auth/agent/code and show the user the new user_code."
    });
    let stub = Stub::start(vec![(TOKEN, vec![(400, refused)])]).await;
    let home = Home::new("refused-code");
    let out = keenable(&home, &stub.base, &["login", "--complete", "-"], "dev_1").await;
    assert_eq!(out.status.code(), Some(1));
    let stdout = text(&out.stdout);
    assert!(!stdout.contains("/v1/auth"), "{stdout}");
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["fix"], v["hint"], "{v}");
    let fix = v["fix"].as_str().unwrap();
    assert!(fix.contains("keenable login --non-interactive"), "{v}");
}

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
    assert!(stderr.contains("Login is paused."), "{stderr}");
    assert!(stderr.contains("Try again later."), "{stderr}");
    assert_eq!(stderr.matches("Try again later.").count(), 1, "{stderr}");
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
    let out = keenable(
        &home,
        &stub.base,
        &["login", "--api-key", "-"],
        "keen_bad\n",
    )
    .await;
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
    let out = keenable(&home, &base, &["login", "--api-key", "-"], "keen_maybe\n").await;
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
    let stderr = text(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert_eq!(home.saved_key(&stub.base).as_deref(), Some("keen_piped"));
    let stderr = stderr.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(!stderr.contains("on the command line"), "{stderr}");
}

#[tokio::test]
async fn a_key_given_as_an_argument_is_refused_and_never_sent() {
    // The stub would accept the key: the refusal must come before any request.
    let stub = Stub::start(vec![(USER, vec![(200, json!({"id": "u_1"}))])]).await;
    let home = Home::new("argv-key");
    let out = keenable(&home, &stub.base, &["login", "--api-key", "keen_argv"], "").await;
    let stderr = text(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert_eq!(home.saved_key(&stub.base), None);
    assert!(stub.seen(USER).is_empty(), "the key was sent to the API");
    // Other users of the machine can read arguments; the error names the
    // stdin form and never the key.
    let said = stderr.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        said.contains("An API key given as an argument is not accepted"),
        "{stderr}"
    );
    assert!(said.contains("keenable login --api-key -"), "{stderr}");
    assert!(!stderr.contains("keen_argv"), "{stderr}");
}

#[tokio::test]
async fn a_key_given_as_an_argument_is_refused_before_any_other_check() {
    // A bad API URL and a missing CA file each stop login with their own
    // error; the refusal comes first, so its hint is never lost.
    let home = Home::new("argv-key-first");
    for (api_url, env) in [
        ("http://example.com", &[][..]),
        (
            "http://127.0.0.1:9",
            &[("SSL_CERT_FILE", "/nonexistent/ca.pem")][..],
        ),
    ] {
        let out = keenable_with_env(
            &home,
            api_url,
            &["login", "--api-key", "keen_argv"],
            "",
            env,
        )
        .await;
        let stderr = text(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{stderr}");
        let said = stderr.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            said.contains("An API key given as an argument is not accepted"),
            "{stderr}"
        );
        assert!(said.contains("keenable login --api-key -"), "{stderr}");
        assert!(!stderr.contains("keen_argv"), "{stderr}");
    }
}

#[tokio::test]
async fn a_key_given_as_an_argument_never_replaces_the_saved_key() {
    let stub = Stub::start(vec![(USER, vec![(200, json!({"id": "u_1"}))])]).await;
    let home = Home::new("argv-key-keeps");
    let saved = keenable(
        &home,
        &stub.base,
        &["login", "--api-key", "-"],
        "keen_first\n",
    )
    .await;
    assert!(saved.status.success(), "{}", text(&saved.stderr));
    let out = keenable(&home, &stub.base, &["login", "--api-key", "keen_argv"], "").await;
    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stderr));
    assert_eq!(home.saved_key(&stub.base).as_deref(), Some("keen_first"));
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

// ── Agent login (--non-interactive, then --complete) ────────────────

/// stdout must be exactly one line of JSON.
fn json_line(out: &Output) -> Value {
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(stdout.lines().count(), 1, "stdout: {stdout:?}");
    serde_json::from_str(stdout.trim_end()).unwrap_or_else(|e| panic!("{e}: {stdout:?}"))
}

/// A base that never answers HTTP: it accepts and drops every connection.
/// The port stays bound, so no other test's stub can answer in its place.
async fn dead_base() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            drop(stream);
        }
    });
    base
}

fn agent_code(complete: Option<&str>) -> (u16, Value) {
    let mut body = json!({
        "device_code": "dev_123",
        "agent_code": "dev_123",
        "user_code": "ABCD-EFGH",
        "verification_uri": "http://127.0.0.1/link",
        "expires_in": 600,
        "interval": 5,
    });
    if let Some(link) = complete {
        body["verification_uri_complete"] = link.into();
    }
    (200, body)
}

#[tokio::test]
async fn non_interactive_prints_the_handshake_and_exits_without_polling() {
    let complete = "http://127.0.0.1/link?code=ABCD-EFGH";
    let stub = Stub::start(vec![(CODE, vec![agent_code(Some(complete))])]).await;
    let home = Home::new("agent-start");

    let out = keenable(&home, &stub.base, &["login", "--non-interactive"], "").await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let v = json_line(&out);
    assert_eq!(v["browser_url"], complete);
    assert_eq!(v["verification_code"], "ABCD-EFGH");
    assert_eq!(v["expires_in"], 600);
    assert_eq!(v["interval"], 5);
    let next_step = v["next_step"].as_array().unwrap();
    assert_eq!(
        next_step[..4],
        json!(["keenable", "login", "--complete", "--attempt"])
            .as_array()
            .unwrap()[..]
    );
    // The attempt names this login; it is not the device code.
    assert_eq!(next_step[4], home.pending()["attempt"]);
    assert!(!next_step[4].as_str().unwrap().is_empty());
    assert_eq!(
        next_step[5..7],
        json!(["--interval", "5"]).as_array().unwrap()[..]
    );
    assert_eq!(next_step[7], "--expires-at");
    assert_eq!(next_step.len(), 9);
    let expires_at: u64 = next_step[8].as_str().unwrap().parse().unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    assert!(
        (now + 590..=now + 600).contains(&expires_at),
        "{expires_at}"
    );
    // The device code redeems the key: it is not printed, so it is not an
    // argument of step 2 either. It waits in a file only the user can read.
    let stderr = text(&out.stderr);
    assert!(stderr.contains("enter code ABCD-EFGH"), "{stderr}");
    assert!(stderr.contains("next_step"), "{stderr}");
    assert!(!stderr.contains("dev_123"), "{stderr}");
    assert!(!text(&out.stdout).contains("dev_123"));
    assert_eq!(home.pending_code().as_deref(), Some("dev_123"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(home.pending_login_file())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    // One code request, no polling, nothing saved.
    assert_eq!(stub.seen(CODE).len(), 1);
    assert!(stub.seen(TOKEN).is_empty());
    assert!(home.config().get("api_keys").is_none());
}

#[tokio::test]
async fn keenable_non_interactive_makes_plain_login_print_the_handshake() {
    let stub = Stub::start(vec![(CODE, vec![agent_code(None)])]).await;
    let home = Home::new("env-agent-start");

    let out = keenable_with_env(
        &home,
        &stub.base,
        &["login"],
        "",
        &[("KEENABLE_NON_INTERACTIVE", "True")],
    )
    .await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let v = json_line(&out);
    assert_eq!(v["verification_code"], "ABCD-EFGH");
    // The same handshake as --non-interactive (its shape is tested there).
    assert_eq!(
        v["next_step"].as_array().unwrap()[..3],
        json!(["keenable", "login", "--complete"])
            .as_array()
            .unwrap()[..]
    );

    // Step 1 only: one code request, no polling, nothing saved.
    assert_eq!(stub.seen(CODE).len(), 1);
    assert!(stub.seen(TOKEN).is_empty());
    assert!(home.config().get("api_keys").is_none());
}

#[tokio::test]
async fn keenable_non_interactive_leaves_login_api_key_alone() {
    // --api-key is already non-interactive: it checks and saves the key as
    // usual and never asks for a device code.
    let stub = Stub::start(vec![
        (USER, vec![(200, json!({"id": "u_1"}))]),
        (CODE, vec![agent_code(None)]),
    ])
    .await;
    let home = Home::new("env-agent-key");

    let out = keenable_with_env(
        &home,
        &stub.base,
        &["login", "--api-key", "-"],
        "keen_test\n",
        &[("KEENABLE_NON_INTERACTIVE", "1")],
    )
    .await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(out.stdout.is_empty(), "stdout: {}", text(&out.stdout));
    assert_eq!(stub.seen(USER).len(), 1);
    assert!(stub.seen(CODE).is_empty());
    assert_eq!(home.saved_key(&stub.base).as_deref(), Some("keen_test"));
}

#[tokio::test]
async fn non_interactive_refuses_a_link_that_is_not_a_web_page() {
    let (status, mut reply) = agent_code(None);
    reply["verification_uri"] = "file:///etc/passwd".into();
    reply["verification_uri_complete"] = "javascript:alert(1)".into();
    let stub = Stub::start(vec![(CODE, vec![(status, reply)])]).await;
    let home = Home::new("agent-badlink");

    let out = keenable(&home, &stub.base, &["login", "--non-interactive"], "").await;
    assert_eq!(out.status.code(), Some(1));
    let v = json_line(&out);
    assert_eq!(v["error"], "Login failed");
    assert!(
        v["message"].as_str().unwrap().contains("not a web page"),
        "{v}"
    );
    assert!(v["hint"].as_str().unwrap().contains("--api-key -"), "{v}");
    assert!(text(&out.stderr).contains("error: Login failed"));
}

#[tokio::test]
async fn non_interactive_reports_a_refused_code_request_as_json() {
    let body = json!({
        "error": "Too many requests",
        "type": "rate_limit_error",
        "code": "rate_limited",
        "message": "Slow down",
    });
    let stub = Stub::start(vec![(CODE, vec![(429, body)])]).await;
    let home = Home::new("agent-429");

    let out = keenable(&home, &stub.base, &["login", "--non-interactive"], "").await;
    assert_eq!(out.status.code(), Some(4), "{}", text(&out.stderr));
    let v = json_line(&out);
    assert_eq!(v["code"], "rate_limited");
    assert!(v["hint"].is_string(), "{v}");
}

#[tokio::test]
async fn non_interactive_keeps_the_status_of_a_code_response_that_is_not_json() {
    let stub = Stub::start(vec![(
        CODE,
        vec![(200, json!("<html>Proxy sign-in</html>"))],
    )])
    .await;
    let home = Home::new("agent-html-200");

    let out = keenable(&home, &stub.base, &["login", "--non-interactive"], "").await;
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    let v = json_line(&out);
    assert!(
        v["error"]
            .as_str()
            .unwrap()
            .contains("Failed to parse code response"),
        "{v}"
    );
    assert_eq!(v["status"], 200, "{v}");
}

#[tokio::test]
async fn non_interactive_reports_a_code_response_cut_off_as_a_network_error() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf).await;
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 100\r\n\r\n{")
                .await;
            drop(stream);
        }
    });
    let home = Home::new("agent-code-cutoff");

    let out = keenable(&home, &base, &["login", "--non-interactive"], "").await;
    assert_eq!(out.status.code(), Some(7), "{}", text(&out.stderr));
    let v = json_line(&out);
    assert!(v.get("status").is_none(), "{v}");
    assert!(v["hint"].is_string(), "{v}");
}

#[tokio::test]
async fn non_interactive_keeps_the_fix_out_of_the_message() {
    let body = json!({
        "error": "Service unavailable",
        "type": "api_error",
        "error_description": "Login is paused.",
        "fix": "Try again later.",
    });
    let stub = Stub::start(vec![(CODE, vec![(503, body)])]).await;
    let home = Home::new("agent-fix-once");

    let out = keenable(&home, &stub.base, &["login", "--non-interactive"], "").await;
    assert_eq!(out.status.code(), Some(9), "{}", text(&out.stderr));
    let v = json_line(&out);
    assert_eq!(v["message"], "Login is paused.", "{v}");
    assert_eq!(v["fix"], "Try again later.", "{v}");
}

#[tokio::test]
async fn a_plain_text_refusal_keeps_its_reason() {
    let stub = Stub::start(vec![(
        CODE,
        vec![(403, json!("Logins from this network are blocked.\n"))],
    )])
    .await;
    let home = Home::new("agent-plain-text");
    let out = keenable(&home, &stub.base, &["login", "--non-interactive"], "").await;
    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stderr));
    let v = json_line(&out);
    assert_eq!(v["error"], "HTTP 403 Forbidden", "{v}");
    assert_eq!(v["message"], "Logins from this network are blocked.", "{v}");

    let home = Home::new("plain-text");
    let out = keenable(&home, &stub.base, &["login"], "").await;
    let stderr = text(&out.stderr);
    assert!(
        stderr.contains("Logins from this network are blocked."),
        "{stderr}"
    );
}

#[tokio::test]
async fn a_json_refusal_with_only_a_detail_keeps_its_reason() {
    let stub = Stub::start(vec![(
        CODE,
        vec![(
            403,
            json!({"detail": "Logins from this network are blocked."}),
        )],
    )])
    .await;
    let home = Home::new("agent-detail");
    let out = keenable(&home, &stub.base, &["login", "--non-interactive"], "").await;
    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stderr));
    let v = json_line(&out);
    assert_eq!(v["message"], "Logins from this network are blocked.", "{v}");
}

#[tokio::test]
async fn non_interactive_network_failure_exits_7() {
    let home = Home::new("agent-net");

    let out = keenable(
        &home,
        &dead_base().await,
        &["login", "--non-interactive"],
        "",
    )
    .await;
    assert_eq!(out.status.code(), Some(7), "{}", text(&out.stderr));
    let v = json_line(&out);
    assert_eq!(v["error"], "Request failed");
    assert!(text(&out.stderr).contains("error: Request failed"));
}

#[tokio::test]
async fn non_interactive_exits_with_the_status_code_for_a_missing_endpoint() {
    // A KEENABLE_API_URL with a wrong path prefix: the stub answers 404.
    let stub = Stub::start(vec![]).await;
    let home = Home::new("agent-404");

    let out = keenable(&home, &stub.base, &["login", "--non-interactive"], "").await;
    assert_eq!(out.status.code(), Some(6), "{}", text(&out.stderr));
    assert!(json_line(&out)["error"].is_string());
}

#[tokio::test]
async fn complete_polls_until_approved_then_saves_the_key() {
    let pending = json!({
        "error": "authorization_pending",
        "code": "authorization_pending",
        "interval": 1,
    });
    let approved = json!({
        "api_key": "keen_agent",
        "access_token": "keen_agent",
        "token_type": "Bearer",
        "key_id": "key_1",
        "org_id": "org_1",
        "label": "box-cli",
    });
    let stub = Stub::start(vec![(TOKEN, vec![(400, pending), (200, approved)])]).await;
    let home = Home::new("agent-complete");

    let out = keenable(&home, &stub.base, &["login", "--complete", "dev_123"], "").await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    // The identity the token response carried, never the key itself.
    assert_eq!(
        json_line(&out),
        json!({"ok": true, "org_id": "org_1", "key_id": "key_1", "label": "box-cli"})
    );
    let stderr = text(&out.stderr);
    assert!(stderr.contains("keenable configure-mcp --all"), "{stderr}");
    assert_eq!(home.saved_key(&stub.base).as_deref(), Some("keen_agent"));

    let polls = stub.seen(TOKEN);
    assert_eq!(polls.len(), 2, "{polls:?}");
    for poll in &polls {
        let body = poll.body.as_ref().unwrap();
        assert_eq!(body["device_code"], "dev_123");
        assert_eq!(body["client_id"], "keenable-cli");
    }
}

/// A message as written: the terminal wraps long ones over several lines.
fn unwrapped(stderr: &str) -> String {
    stderr.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[tokio::test]
async fn the_two_steps_log_in_without_the_device_code_in_any_argument() {
    let approved = json!({"api_key": "keen_agent"});
    let stub = Stub::start(vec![
        (CODE, vec![agent_code(None)]),
        (TOKEN, vec![(200, approved)]),
    ])
    .await;
    let home = Home::new("agent-two-steps");

    let out = keenable(&home, &stub.base, &["login", "--non-interactive"], "").await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let next_step: Vec<String> = json_line(&out)["next_step"]
        .as_array()
        .unwrap()
        .iter()
        .map(|arg| arg.as_str().unwrap().to_string())
        .collect();
    assert!(!next_step.iter().any(|arg| arg.contains("dev_123")));

    // Run next_step as printed, without its program name.
    let args: Vec<&str> = next_step[1..].iter().map(String::as_str).collect();
    let out = keenable(&home, &stub.base, &args, "").await;
    let stderr = text(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    assert_eq!(json_line(&out)["ok"], true);
    assert_eq!(
        stub.seen(TOKEN)[0].body.as_ref().unwrap()["device_code"],
        "dev_123"
    );
    assert_eq!(home.saved_key(&stub.base).as_deref(), Some("keen_agent"));
    assert!(
        !unwrapped(&stderr).contains("on the command line"),
        "{stderr}"
    );
    // The code is spent: nothing is left to read.
    assert_eq!(home.pending_code(), None);
}

#[tokio::test]
async fn complete_without_a_code_needs_a_login_that_waits() {
    let stub = Stub::start(vec![]).await;
    let home = Home::new("agent-no-pending");

    let out = keenable(&home, &stub.base, &["login", "--complete"], "").await;
    assert_eq!(out.status.code(), Some(1));
    let v = json_line(&out);
    assert_eq!(v["message"], "No login is waiting to be completed");
    assert!(
        v["hint"].as_str().unwrap().contains("--non-interactive"),
        "{v}"
    );
    assert!(stub.seen(TOKEN).is_empty());
}

#[tokio::test]
async fn a_code_saved_for_another_api_address_is_not_used() {
    let stub = Stub::start(vec![(CODE, vec![agent_code(None)])]).await;
    let other = Stub::start(vec![]).await;
    let home = Home::new("agent-other-base");

    let out = keenable(&home, &stub.base, &["login", "--non-interactive"], "").await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));

    let out = keenable(&home, &other.base, &["login", "--complete"], "").await;
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        json_line(&out)["message"],
        "No login is waiting to be completed"
    );
    assert!(other.seen(TOKEN).is_empty());
}

#[tokio::test]
async fn a_denied_login_forgets_the_saved_code() {
    let denied = json!({"error": "access_denied", "code": "device_code_denied"});
    let stub = Stub::start(vec![
        (CODE, vec![agent_code(None)]),
        (TOKEN, vec![(400, denied)]),
    ])
    .await;
    let home = Home::new("agent-denied-saved");

    let out = keenable(&home, &stub.base, &["login", "--non-interactive"], "").await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(home.pending_code().as_deref(), Some("dev_123"));

    let out = keenable(&home, &stub.base, &["login", "--complete"], "").await;
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(json_line(&out)["code"], "device_code_denied");
    assert_eq!(home.pending_code(), None);
}

/// Step 1 against `stub`: the `next_step` it printed, without the program name.
async fn start_login(home: &Home, base: &str) -> Vec<String> {
    let out = keenable(home, base, &["login", "--non-interactive"], "").await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    json_line(&out)["next_step"].as_array().unwrap()[1..]
        .iter()
        .map(|arg| arg.as_str().unwrap().to_string())
        .collect()
}

fn as_args(next_step: &[String]) -> Vec<&str> {
    next_step.iter().map(String::as_str).collect()
}

fn agent_code_named(device_code: &str) -> (u16, Value) {
    let (status, mut body) = agent_code(None);
    body["device_code"] = device_code.into();
    body["agent_code"] = device_code.into();
    (status, body)
}

#[tokio::test]
async fn a_next_step_of_a_replaced_login_does_not_redeem_the_newer_one() {
    // Two agents share a home. The second login replaces the first; the
    // first agent's command must not collect the key the person approved
    // through the second agent's link.
    let stub = Stub::start(vec![
        (
            CODE,
            vec![agent_code_named("dev_a"), agent_code_named("dev_b")],
        ),
        (TOKEN, vec![approved()]),
    ])
    .await;
    let home = Home::new("agent-replaced");
    let first = start_login(&home, &stub.base).await;
    let second = start_login(&home, &stub.base).await;
    assert_ne!(first, second);

    let out = keenable(&home, &stub.base, &as_args(&first), "").await;
    assert_eq!(out.status.code(), Some(1));
    let v = json_line(&out);
    assert!(v["message"].as_str().unwrap().contains("replaced"), "{v}");
    assert!(stub.seen(TOKEN).is_empty());
    // The newer login still waits, and its own command finishes it.
    assert_eq!(home.pending_code().as_deref(), Some("dev_b"));
    let out = keenable(&home, &stub.base, &as_args(&second), "").await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(
        stub.seen(TOKEN)[0].body.as_ref().unwrap()["device_code"],
        "dev_b"
    );
}

#[tokio::test]
async fn a_finished_code_leaves_another_saved_login_alone() {
    let denied = json!({"error": "access_denied", "code": "device_code_denied"});
    let stub = Stub::start(vec![
        (CODE, vec![agent_code(None)]),
        (TOKEN, vec![(400, denied)]),
    ])
    .await;
    let home = Home::new("agent-other-code");
    start_login(&home, &stub.base).await;

    // Another code is refused: the saved login is not that code's.
    let out = keenable(
        &home,
        &stub.base,
        &["login", "--complete", "-"],
        "dev_other\n",
    )
    .await;
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(home.pending_code().as_deref(), Some("dev_123"));
}

#[tokio::test]
async fn a_code_refused_by_another_api_leaves_the_saved_login_alone() {
    let denied = json!({"error": "access_denied", "code": "device_code_denied"});
    let first = Stub::start(vec![(CODE, vec![agent_code(None)])]).await;
    let second = Stub::start(vec![(TOKEN, vec![(400, denied)])]).await;
    let home = Home::new("agent-other-api");
    start_login(&home, &first.base).await;

    // The same code, sent to an API that never issued it.
    let out = keenable(
        &home,
        &second.base,
        &["login", "--complete", "-"],
        "dev_123\n",
    )
    .await;
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(second.seen(TOKEN).len(), 1);
    assert_eq!(home.pending_code().as_deref(), Some("dev_123"));
}

#[tokio::test]
async fn a_finished_code_leaves_a_saved_login_it_cannot_read_alone() {
    // Not JSON, and not text at all: neither can be shown to be this login's.
    for saved in [b"not json".as_slice(), &[0xff, 0xfe, 0x00, 0x80]] {
        let stub = Stub::start(vec![(TOKEN, vec![approved()])]).await;
        let home = Home::new("agent-unread-pending");
        std::fs::write(home.pending_login_file(), saved).unwrap();

        let args = ["login", "--complete", "-"];
        let out = keenable(&home, &stub.base, &args, "dev_other\n").await;
        assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
        assert_eq!(std::fs::read(home.pending_login_file()).unwrap(), saved);
    }
}

#[tokio::test]
async fn attempt_is_refused_with_a_device_code_from_the_caller() {
    let stub = Stub::start(vec![(TOKEN, vec![approved()])]).await;
    let home = Home::new("agent-attempt-with-code");

    // Nothing is piped in: the command ends before it reads stdin.
    for (args, in_argv) in [
        (["login", "--complete", "-", "--attempt", "a1"], false),
        (
            ["login", "--complete", "dev_secret", "--attempt", "a1"],
            true,
        ),
    ] {
        let out = keenable(&home, &stub.base, &args, "").await;
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        let message = json_line(&out)["message"].as_str().unwrap().to_string();
        assert!(message.contains("--attempt"), "{message}");
        assert!(!text(&out.stdout).contains("dev_secret"));
        let stderr = unwrapped(&text(&out.stderr));
        assert!(!stderr.contains("dev_secret"));
        // A code in an argument was readable by others, refused or not.
        let warned = stderr.contains("The device code is on the command line");
        assert_eq!(warned, in_argv, "{args:?}");
    }
    assert!(stub.seen(TOKEN).is_empty());
    assert_eq!(home.saved_key(&stub.base), None);
}

#[tokio::test]
async fn a_saved_code_is_found_under_another_spelling_of_the_api_address() {
    let stub = Stub::start(vec![
        (CODE, vec![agent_code(None)]),
        (TOKEN, vec![approved()]),
    ])
    .await;
    let home = Home::new("agent-same-base");
    let next_step = start_login(&home, &stub.base).await;

    let spelled = stub.base.replace("http://127.0.0.1", "HTTP://127.0.0.1") + "/";
    let out = keenable(&home, &spelled, &as_args(&next_step), "").await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
}

#[tokio::test]
async fn a_wait_cut_short_keeps_a_saved_code_that_has_not_expired() {
    let stub = Stub::start(vec![
        (CODE, vec![agent_code(None)]),
        (TOKEN, vec![approved()]),
    ])
    .await;
    let home = Home::new("agent-short-wait");
    let next_step = start_login(&home, &stub.base).await;

    let out = keenable(
        &home,
        &stub.base,
        &["login", "--complete", "--expires-at", "1"],
        "",
    )
    .await;
    assert_eq!(out.status.code(), Some(1));
    assert!(stub.seen(TOKEN).is_empty());
    // The answer sends the agent back to its next_step, not for a new code.
    let v = json_line(&out);
    assert!(!v["message"].as_str().unwrap().contains("expired"), "{v}");
    let hint = v["hint"].as_str().unwrap();
    assert!(hint.contains("next_step"), "{v}");
    assert!(!hint.contains("for a new code"), "{v}");
    // Nothing was asked of the server: the code is as good as before.
    assert_eq!(home.pending_code().as_deref(), Some("dev_123"));
    let out = keenable(&home, &stub.base, &as_args(&next_step), "").await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
}

#[tokio::test]
async fn a_saved_code_survives_a_failing_login_service_and_finishes_later() {
    let unavailable = (
        503,
        json!({"error": "Service unavailable", "type": "api_error"}),
    );
    let stub = Stub::start(vec![
        (CODE, vec![agent_code(None)]),
        (
            TOKEN,
            vec![
                unavailable.clone(),
                unavailable.clone(),
                unavailable.clone(),
                unavailable,
                approved(),
            ],
        ),
    ])
    .await;
    let home = Home::new("agent-saved-503");
    let next_step = start_login(&home, &stub.base).await;

    let out = keenable(&home, &stub.base, &as_args(&next_step), "").await;
    assert_eq!(out.status.code(), Some(9), "{}", text(&out.stderr));
    assert_eq!(stub.seen(TOKEN).len(), 4);
    assert_eq!(home.pending_code().as_deref(), Some("dev_123"));

    // The hint says to run the same command again: it must still work.
    let out = keenable(&home, &stub.base, &as_args(&next_step), "").await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(home.pending_code(), None);
}

#[tokio::test]
async fn a_saved_code_survives_a_dead_network() {
    let stub = Stub::start(vec![(CODE, vec![agent_code(None)])]).await;
    let home = Home::new("agent-saved-net");
    start_login(&home, &stub.base).await;
    // The same login, with the API address now unreachable.
    let dead = dead_base().await;
    let mut saved = home.pending();
    saved["api_base"] = dead.clone().into();
    std::fs::write(home.pending_login_file(), saved.to_string()).unwrap();

    let out = keenable(&home, &dead, &["login", "--complete"], "").await;
    assert_eq!(out.status.code(), Some(7), "{}", text(&out.stderr));
    assert_eq!(home.pending_code().as_deref(), Some("dev_123"));
}

#[tokio::test]
async fn a_saved_login_that_cannot_be_read_is_not_reported_as_none() {
    let stub = Stub::start(vec![]).await;
    let home = Home::new("agent-bad-pending");
    std::fs::write(home.pending_login_file(), "dev_secret not json").unwrap();

    let out = keenable(&home, &stub.base, &["login", "--complete"], "").await;
    assert_eq!(out.status.code(), Some(1));
    let v = json_line(&out);
    let message = v["message"].as_str().unwrap();
    assert!(message.contains("pending-login.json"), "{v}");
    assert!(!message.contains("No login is waiting"), "{v}");
    // The file's content is never quoted, and the file is left for the person.
    assert!(!text(&out.stdout).contains("dev_secret"));
    assert!(!text(&out.stderr).contains("dev_secret"));
    assert!(home.pending_login_file().exists());
    assert!(stub.seen(TOKEN).is_empty());
}

#[tokio::test]
async fn logout_forgets_a_login_that_waits() {
    let stub = Stub::start(vec![(CODE, vec![agent_code(None)])]).await;
    let home = Home::new("agent-logout");
    start_login(&home, &stub.base).await;
    assert!(home.pending_login_file().exists());

    let out = keenable(&home, &stub.base, &["logout"], "").await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(!home.pending_login_file().exists());
}

#[tokio::test]
async fn logout_that_cannot_forget_a_waiting_login_says_so_and_still_removes_the_key() {
    let stub = Stub::start(vec![(USER, vec![(200, json!({"id": "u_1"}))])]).await;
    let home = Home::new("agent-logout-stuck");
    let out = keenable(
        &home,
        &stub.base,
        &["login", "--api-key", "-"],
        "keen_test\n",
    )
    .await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(home.saved_key(&stub.base).as_deref(), Some("keen_test"));
    // A directory in the file's place can't be removed as a file.
    std::fs::create_dir(home.pending_login_file()).unwrap();

    let out = keenable(&home, &stub.base, &["logout"], "").await;
    assert_eq!(out.status.code(), Some(1));
    assert!(unwrapped(&text(&out.stderr)).contains("pending-login.json"));
    assert_eq!(home.saved_key(&stub.base), None);
}

#[tokio::test]
async fn a_device_code_given_as_an_argument_gets_a_warning() {
    let approved = json!({"api_key": "keen_agent"});
    let stub = Stub::start(vec![(TOKEN, vec![(200, approved)])]).await;
    let home = Home::new("agent-argv-warning");

    let out = keenable(&home, &stub.base, &["login", "--complete", "dev_123"], "").await;
    let stderr = text(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    assert!(
        unwrapped(&stderr).contains("The device code is on the command line"),
        "{stderr}"
    );
    // The warning names no code.
    assert!(!stderr.contains("dev_123"), "{stderr}");
}

#[tokio::test]
async fn complete_with_an_expired_code_fails_with_a_json_error() {
    let expired = json!({
        "error": "expired_token",
        "code": "device_code_expired",
        "type": "invalid_request_error",
        "message": "The code expired.",
    });
    let stub = Stub::start(vec![(TOKEN, vec![(400, expired)])]).await;
    let home = Home::new("agent-expired");

    let out = keenable(&home, &stub.base, &["login", "--complete", "dev_old"], "").await;
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    let v = json_line(&out);
    assert_eq!(v["error"], "Login failed");
    assert_eq!(v["code"], "device_code_expired");
    assert!(v["message"].as_str().unwrap().contains("expired"), "{v}");
    assert!(
        v["hint"].as_str().unwrap().contains("--non-interactive"),
        "{v}"
    );
    assert!(text(&out.stderr).contains("error: Login failed"));
    assert!(home.config().get("api_keys").is_none());
}

#[tokio::test]
async fn complete_with_a_denied_code_fails_with_a_json_error() {
    let denied = json!({"error": "access_denied", "code": "device_code_denied"});
    let stub = Stub::start(vec![(TOKEN, vec![(400, denied)])]).await;
    let home = Home::new("agent-denied");

    let out = keenable(&home, &stub.base, &["login", "--complete", "dev_no"], "").await;
    assert_eq!(out.status.code(), Some(1));
    let v = json_line(&out);
    assert_eq!(v["message"], "Authorization was denied.");
    assert_eq!(v["code"], "device_code_denied");
}

#[tokio::test]
async fn complete_with_a_blank_code_sends_nothing() {
    let stub = Stub::start(vec![]).await;
    let home = Home::new("agent-blank");

    let out = keenable(&home, &stub.base, &["login", "--complete", " "], "").await;
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(json_line(&out)["error"], "Login failed");
    assert!(stub.seen(TOKEN).is_empty());
}

#[tokio::test]
async fn complete_refuses_before_polling_when_config_cannot_be_written() {
    let stub = Stub::start(vec![]).await;
    let home = Home::new("agent-badcfg");
    let cfg = home.0.join(".keenable/config.json");
    std::fs::write(&cfg, "not json").unwrap();

    let out = keenable(&home, &stub.base, &["login", "--complete", "dev_123"], "").await;
    assert_eq!(out.status.code(), Some(1));
    let v = json_line(&out);
    assert!(
        v["message"].as_str().unwrap().contains("Not changing"),
        "{v}"
    );
    assert!(stub.seen(TOKEN).is_empty());
    // The file is left as it was.
    assert_eq!(std::fs::read_to_string(&cfg).unwrap(), "not json");
}

#[tokio::test]
async fn the_agent_flags_conflict_with_api_key_and_each_other() {
    let stub = Stub::start(vec![]).await;
    let home = Home::new("agent-conflict");
    for args in [
        &["login", "--non-interactive", "--api-key", "keen_x"][..],
        &["login", "--complete", "dev", "--api-key", "keen_x"],
        &["login", "--non-interactive", "--complete", "dev"],
    ] {
        let out = keenable(&home, &stub.base, args, "").await;
        assert_eq!(out.status.code(), Some(2), "{args:?}");
    }
    assert!(stub.log.lock().unwrap().is_empty());
}

#[tokio::test]
async fn complete_gives_up_on_a_dead_network_with_exit_7() {
    let home = Home::new("agent-complete-net");

    let started = std::time::Instant::now();
    let out = keenable(
        &home,
        &dead_base().await,
        &["login", "--complete", "dev_123"],
        "",
    )
    .await;
    assert_eq!(out.status.code(), Some(7), "{}", text(&out.stderr));
    // A few polls, not the code's whole 10-minute lifetime.
    assert!(started.elapsed() < std::time::Duration::from_secs(60));
    let v = json_line(&out);
    assert_eq!(v["error"], "Request failed");
    assert!(v["hint"].is_string(), "{v}");
}

#[tokio::test]
async fn complete_keeps_the_code_when_the_login_service_keeps_failing() {
    let unavailable = json!({
        "error": "Service unavailable",
        "type": "api_error",
        "code": "device_login_unavailable",
        "message": "Keenable's login store didn't respond.",
    });
    let stub = Stub::start(vec![(TOKEN, vec![(503, unavailable)])]).await;
    let home = Home::new("agent-complete-503");

    let out = keenable(&home, &stub.base, &["login", "--complete", "dev_123"], "").await;
    // A server error (9), not "get a new code" (1): the code is still valid.
    assert_eq!(out.status.code(), Some(9), "{}", text(&out.stderr));
    let v = json_line(&out);
    assert_eq!(v["code"], "device_login_unavailable");
    let hint = v["hint"].as_str().unwrap();
    assert!(hint.contains("same keenable login --complete"), "{hint}");
    assert!(!hint.contains("--non-interactive"), "{hint}");
    assert!(home.config().get("api_keys").is_none());
    // A few retries, then it gives up.
    assert_eq!(stub.seen(TOKEN).len(), 4);
}

#[tokio::test]
async fn non_interactive_keeps_the_error_contract_of_search_and_fetch() {
    // An older server: no v1 type, only the legacy error text, which makes
    // it an authentication error (exit 3), not an invalid request (8).
    let legacy = (
        400,
        json!({"error": "Authentication failed", "message": "Bad client"}),
    );
    let stub = Stub::start(vec![(CODE, vec![legacy])]).await;
    let home = Home::new("agent-legacy-auth");
    let out = keenable(&home, &stub.base, &["login", "--non-interactive"], "").await;
    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stderr));
    let v = json_line(&out);
    assert_eq!(v["error"], "Authentication failed");
    assert_eq!(v["message"], "Bad client");

    // A 429's retry time reaches the agent.
    let limited = (
        429,
        json!({"error": "Too many requests", "type": "rate_limit_error", "retry_after_seconds": 12}),
    );
    let stub = Stub::start(vec![(CODE, vec![limited])]).await;
    let out = keenable(&home, &stub.base, &["login", "--non-interactive"], "").await;
    assert_eq!(out.status.code(), Some(4), "{}", text(&out.stderr));
    let v = json_line(&out);
    assert_eq!(v["retry_after"], 12);
    // A keyless 429 names where to get a key, as search's errors do.
    assert_eq!(v["billing_url"], "https://keenable.ai/console");
}

#[tokio::test]
async fn complete_counts_server_errors_without_a_json_error() {
    // A gateway's page, not the API's JSON error: the body has no `error`.
    let gateway = (502, json!("<html>Bad gateway</html>"));
    let stub = Stub::start(vec![(TOKEN, vec![gateway])]).await;
    let home = Home::new("agent-complete-502");

    let out = keenable(&home, &stub.base, &["login", "--complete", "dev_123"], "").await;
    assert_eq!(out.status.code(), Some(9), "{}", text(&out.stderr));
    let v = json_line(&out);
    assert!(v["message"].as_str().unwrap().contains("HTTP 502"), "{v}");
    assert!(
        v["hint"]
            .as_str()
            .unwrap()
            .contains("same keenable login --complete"),
        "{v}"
    );
    assert_eq!(stub.seen(TOKEN).len(), 4);
}

#[tokio::test]
async fn complete_stops_at_the_expiry_from_next_step() {
    let stub = Stub::start(vec![]).await;
    let home = Home::new("agent-complete-expired-at");

    let args = [
        "login",
        "--complete",
        "dev_123",
        "--interval",
        "5",
        "--expires-at",
        "1",
    ];
    let out = keenable(&home, &stub.base, &args, "").await;
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    let v = json_line(&out);
    assert_eq!(v["message"], "No approval before the device code expired.");
    assert!(
        v["hint"].as_str().unwrap().contains("--non-interactive"),
        "{v}"
    );
    assert!(stub.seen(TOKEN).is_empty());
}

#[tokio::test]
async fn complete_takes_a_device_code_that_starts_with_a_hyphen() {
    let approved = json!({"api_key": "keen_agent"});
    let stub = Stub::start(vec![(TOKEN, vec![(200, approved)])]).await;
    let home = Home::new("agent-complete-hyphen");

    // With `=`: the value is optional, so a separate `-abc123` reads as flags.
    let out = keenable(&home, &stub.base, &["login", "--complete=-abc123"], "").await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(
        stub.seen(TOKEN)[0].body.as_ref().unwrap()["device_code"],
        "-abc123"
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn complete_refuses_before_polling_when_the_config_dir_cannot_be_written() {
    // config.json links into /proc: it reads as missing (an empty config),
    // but nothing can be created there, not even by root.
    let stub = Stub::start(vec![(TOKEN, vec![approved()])]).await;
    let home = Home::new("agent-readonly");
    std::os::unix::fs::symlink(
        "/proc/keenable-config.json",
        home.0.join(".keenable/config.json"),
    )
    .unwrap();

    let out = keenable(&home, &stub.base, &["login", "--complete", "dev_123"], "").await;
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    let v = json_line(&out);
    assert!(
        v["message"].as_str().unwrap().contains("Failed to write"),
        "{v}"
    );
    assert!(v["hint"].as_str().unwrap().contains("writable"), "{v}");
    assert!(stub.seen(TOKEN).is_empty());
}

#[tokio::test]
async fn complete_reads_the_device_code_from_stdin() {
    let approved = json!({"api_key": "keen_agent"});
    let stub = Stub::start(vec![(TOKEN, vec![(200, approved)])]).await;
    let home = Home::new("agent-complete-stdin");

    let out = keenable(
        &home,
        &stub.base,
        &["login", "--complete", "-"],
        "\n dev_piped \n",
    )
    .await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(
        stub.seen(TOKEN)[0].body.as_ref().unwrap()["device_code"],
        "dev_piped"
    );

    // Nothing on stdin: a JSON error, no request.
    let stub = Stub::start(vec![]).await;
    let out = keenable(&home, &stub.base, &["login", "--complete", "-"], "").await;
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(json_line(&out)["message"], "No device code on stdin");
    assert!(stub.seen(TOKEN).is_empty());
}

#[tokio::test]
async fn complete_masks_the_key_and_keeps_one_line_when_the_server_echoes_it() {
    let key = "keen_abcdefghijklmnopwxyz";
    let approved = json!({"api_key": key, "key_id": key, "label": format!("cli\u{2028}{key}")});
    let stub = Stub::start(vec![(TOKEN, vec![(200, approved)])]).await;
    let home = Home::new("agent-complete-echo");

    let out = keenable(&home, &stub.base, &["login", "--complete", "dev_123"], "").await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(!stdout.contains(key), "{stdout}");
    // U+2028 is escaped, so the JSON stays one line for any reader.
    assert!(!stdout.contains('\u{2028}'), "{stdout:?}");
    assert_eq!(json_line(&out)["key_id"], "keen_…wxyz");
    assert_eq!(home.saved_key(&stub.base).as_deref(), Some(key));
}

#[tokio::test]
async fn complete_takes_the_largest_expiry_and_interval_without_panicking() {
    let stub = Stub::start(vec![(TOKEN, vec![approved()])]).await;
    let home = Home::new("agent-complete-max");
    let max = u64::MAX.to_string();

    let args = [
        "login",
        "--complete",
        "dev_123",
        "--interval",
        &max,
        "--expires-at",
        &max,
    ];
    let out = keenable(&home, &stub.base, &args, "").await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(json_line(&out)["ok"], true);
}

#[tokio::test]
async fn complete_counts_a_body_that_never_arrives_as_a_network_error() {
    // Headers, then the connection drops before the promised body.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf).await;
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 100\r\n\r\n{")
                .await;
            drop(stream);
        }
    });
    let home = Home::new("agent-complete-cutoff");

    let out = keenable(&home, &base, &["login", "--complete", "dev_123"], "").await;
    assert_eq!(out.status.code(), Some(7), "{}", text(&out.stderr));
    assert!(json_line(&out)["hint"].is_string());
    assert!(home.config().get("api_keys").is_none());
}
