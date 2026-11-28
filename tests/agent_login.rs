//! The two-step agent login (`keenable login --non-interactive`, then
//! `keenable login --complete <DEVICE_CODE>`): the built binary against a
//! loopback stub of the device-login endpoints. No request leaves the
//! machine.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

/// A canned answer: status and JSON body.
type Reply = (u16, String);

#[derive(Default)]
struct Stub {
    /// The answer to `POST /v1/auth/agent/code`.
    code: Option<Reply>,
    /// Answers to `POST /v1/auth/agent/token`, in order; the last repeats.
    token: VecDeque<Reply>,
    /// Every request: path and body.
    seen: Vec<(String, String)>,
}

type Shared = Arc<Mutex<Stub>>;

async fn spawn_stub(stub: Stub) -> (u16, Shared) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let shared = Arc::new(Mutex::new(stub));
    let state = shared.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let state = state.clone();
            tokio::spawn(async move {
                let _ = serve(stream, state).await;
            });
        }
    });
    (port, shared)
}

async fn serve(stream: TcpStream, state: Shared) -> std::io::Result<()> {
    let mut stream = BufReader::new(stream);
    let mut line = String::new();
    stream.read_line(&mut line).await?;
    let path = line
        .split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .to_string();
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
    let mut body = vec![0; content_length];
    stream.read_exact(&mut body).await?;

    let (status, payload) = {
        let mut stub = state.lock().unwrap();
        stub.seen
            .push((path.clone(), String::from_utf8_lossy(&body).into_owned()));
        match path.as_str() {
            "/v1/auth/agent/code" => stub.code.clone(),
            "/v1/auth/agent/token" if stub.token.len() > 1 => stub.token.pop_front(),
            "/v1/auth/agent/token" => stub.token.front().cloned(),
            _ => None,
        }
        .unwrap_or((404, r#"{"error":"Not found"}"#.to_string()))
    };
    let response = format!(
        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{payload}",
        payload.len(),
    );
    stream.get_mut().write_all(response.as_bytes()).await?;
    stream.get_mut().shutdown().await
}

/// A fresh `KEENABLE_HOME`, under /tmp on Unix (daemon socket path limit).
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
    dir
}

async fn keenable(home: &Path, port: u16, args: &[&str]) -> Output {
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_keenable"));
    cmd.args(args)
        .env("KEENABLE_HOME", home)
        .env("KEENABLE_API_URL", format!("http://127.0.0.1:{port}"))
        .env("KEENABLE_APP_TITLE", "keenable-cli-test")
        .stdin(std::process::Stdio::null());
    for var in [
        "KEENABLE_API_KEY",
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "all_proxy",
    ] {
        cmd.env_remove(var);
    }
    tokio::time::timeout(std::time::Duration::from_secs(90), cmd.output())
        .await
        .expect("keenable timed out")
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// stdout must be exactly one line of JSON.
fn json_line(out: &Output) -> serde_json::Value {
    let stdout = text(&out.stdout);
    assert_eq!(stdout.lines().count(), 1, "stdout: {stdout:?}");
    serde_json::from_str(stdout.trim_end()).unwrap_or_else(|e| panic!("{e}: {stdout:?}"))
}

fn read_config(home: &Path) -> serde_json::Value {
    std::fs::read_to_string(home.join(".keenable/config.json"))
        .map(|s| serde_json::from_str(&s).unwrap())
        .unwrap_or_default()
}

fn code_reply(port: u16, complete: Option<&str>) -> Reply {
    let mut body = serde_json::json!({
        "device_code": "dev_123",
        "agent_code": "dev_123",
        "user_code": "ABCD-EFGH",
        "verification_uri": format!("http://127.0.0.1:{port}/link"),
        "expires_in": 600,
        "interval": 5,
    });
    if let Some(link) = complete {
        body["verification_uri_complete"] = link.into();
    }
    (200, body.to_string())
}

#[tokio::test]
async fn non_interactive_prints_the_handshake_and_exits_without_polling() {
    let (port, stub) = spawn_stub(Stub::default()).await;
    let complete = format!("http://127.0.0.1:{port}/link?code=ABCD-EFGH");
    stub.lock().unwrap().code = Some(code_reply(port, Some(&complete)));
    let home = temp_home("agent-start");

    let out = keenable(&home, port, &["login", "--non-interactive"]).await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let v = json_line(&out);
    assert_eq!(v["browser_url"], complete.as_str());
    assert_eq!(v["verification_code"], "ABCD-EFGH");
    assert_eq!(v["expires_in"], 600);
    assert_eq!(v["interval"], 5);
    assert_eq!(
        v["next_step"],
        serde_json::json!(["keenable", "login", "--complete", "dev_123"])
    );
    let stderr = text(&out.stderr);
    assert!(
        stderr.contains("keenable login --complete dev_123"),
        "{stderr}"
    );

    // One code request, no polling, nothing saved.
    let seen = stub.lock().unwrap().seen.clone();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(seen[0].0, "/v1/auth/agent/code");
    assert!(read_config(&home).get("api_keys").is_none());
}

#[tokio::test]
async fn non_interactive_refuses_a_link_that_is_not_a_web_page() {
    let (port, stub) = spawn_stub(Stub::default()).await;
    let mut reply: serde_json::Value = serde_json::from_str(&code_reply(port, None).1).unwrap();
    reply["verification_uri"] = "file:///etc/passwd".into();
    reply["verification_uri_complete"] = "javascript:alert(1)".into();
    stub.lock().unwrap().code = Some((200, reply.to_string()));
    let home = temp_home("agent-badlink");

    let out = keenable(&home, port, &["login", "--non-interactive"]).await;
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
    let body = r#"{"error":"Too many requests","type":"rate_limit_error","code":"rate_limited","message":"Slow down"}"#;
    let (port, _stub) = spawn_stub(Stub {
        code: Some((429, body.into())),
        ..Default::default()
    })
    .await;
    let home = temp_home("agent-429");

    let out = keenable(&home, port, &["login", "--non-interactive"]).await;
    assert_eq!(out.status.code(), Some(4), "{}", text(&out.stderr));
    let v = json_line(&out);
    assert_eq!(v["code"], "rate_limited");
    assert!(v["hint"].is_string(), "{v}");
}

#[tokio::test]
async fn non_interactive_network_failure_exits_7() {
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let home = temp_home("agent-net");

    let out = keenable(&home, port, &["login", "--non-interactive"]).await;
    assert_eq!(out.status.code(), Some(7), "{}", text(&out.stderr));
    let v = json_line(&out);
    assert_eq!(v["error"], "Request failed");
    assert!(text(&out.stderr).contains("error: Request failed"));
}

#[tokio::test]
async fn complete_polls_until_approved_then_saves_the_key() {
    let pending =
        r#"{"error":"authorization_pending","code":"authorization_pending","interval":1}"#;
    let (port, stub) = spawn_stub(Stub {
        token: VecDeque::from([
            (400, pending.to_string()),
            (
                200,
                r#"{"api_key":"keen_agent","access_token":"keen_agent","token_type":"Bearer","key_id":"key_1","org_id":"org_1","label":"box-cli"}"#.to_string(),
            ),
        ]),
        ..Default::default()
    })
    .await;
    let home = temp_home("agent-complete");

    let out = keenable(&home, port, &["login", "--complete", "dev_123"]).await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    // The identity the token response carried, never the key itself.
    assert_eq!(
        json_line(&out),
        serde_json::json!({"ok": true, "org_id": "org_1", "key_id": "key_1", "label": "box-cli"})
    );
    let stderr = text(&out.stderr);
    assert!(stderr.contains("keenable configure-mcp --all"), "{stderr}");

    let base = format!("http://127.0.0.1:{port}");
    assert_eq!(read_config(&home)["api_keys"][&base], "keen_agent");

    let seen = stub.lock().unwrap().seen.clone();
    assert_eq!(seen.len(), 2, "{seen:?}");
    for (path, body) in &seen {
        assert_eq!(path, "/v1/auth/agent/token");
        let body: serde_json::Value = serde_json::from_str(body).unwrap();
        assert_eq!(body["device_code"], "dev_123");
        assert_eq!(body["client_id"], "keenable-cli");
    }
}

#[tokio::test]
async fn complete_with_an_expired_code_fails_with_a_json_error() {
    let expired = r#"{"error":"expired_token","code":"device_code_expired","type":"invalid_request_error","message":"The code expired."}"#;
    let (port, _stub) = spawn_stub(Stub {
        token: VecDeque::from([(400, expired.to_string())]),
        ..Default::default()
    })
    .await;
    let home = temp_home("agent-expired");

    let out = keenable(&home, port, &["login", "--complete", "dev_old"]).await;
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
    assert!(read_config(&home).get("api_keys").is_none());
}

#[tokio::test]
async fn complete_with_a_denied_code_fails_with_a_json_error() {
    let denied = r#"{"error":"access_denied","code":"device_code_denied"}"#;
    let (port, _stub) = spawn_stub(Stub {
        token: VecDeque::from([(400, denied.to_string())]),
        ..Default::default()
    })
    .await;
    let home = temp_home("agent-denied");

    let out = keenable(&home, port, &["login", "--complete", "dev_no"]).await;
    assert_eq!(out.status.code(), Some(1));
    let v = json_line(&out);
    assert_eq!(v["message"], "Authorization was denied.");
    assert_eq!(v["code"], "device_code_denied");
}

#[tokio::test]
async fn complete_with_a_blank_code_sends_nothing() {
    let (port, stub) = spawn_stub(Stub::default()).await;
    let home = temp_home("agent-blank");

    let out = keenable(&home, port, &["login", "--complete", " "]).await;
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(json_line(&out)["error"], "Login failed");
    assert!(stub.lock().unwrap().seen.is_empty());
}

#[tokio::test]
async fn complete_refuses_before_polling_when_config_cannot_be_written() {
    let (port, stub) = spawn_stub(Stub::default()).await;
    let home = temp_home("agent-badcfg");
    std::fs::write(home.join(".keenable/config.json"), "not json").unwrap();

    let out = keenable(&home, port, &["login", "--complete", "dev_123"]).await;
    assert_eq!(out.status.code(), Some(1));
    let v = json_line(&out);
    assert!(
        v["message"].as_str().unwrap().contains("Not changing"),
        "{v}"
    );
    assert!(stub.lock().unwrap().seen.is_empty());
    // The file is left as it was.
    assert_eq!(
        std::fs::read_to_string(home.join(".keenable/config.json")).unwrap(),
        "not json"
    );
}

#[tokio::test]
async fn the_agent_flags_conflict_with_api_key_and_each_other() {
    let (port, stub) = spawn_stub(Stub::default()).await;
    let home = temp_home("agent-conflict");
    for args in [
        &["login", "--non-interactive", "--api-key", "keen_x"][..],
        &["login", "--complete", "dev", "--api-key", "keen_x"],
        &["login", "--non-interactive", "--complete", "dev"],
    ] {
        let out = keenable(&home, port, args).await;
        assert_eq!(out.status.code(), Some(2), "{args:?}");
    }
    assert!(stub.lock().unwrap().seen.is_empty());
}

#[tokio::test]
async fn complete_gives_up_on_a_dead_network_with_exit_7() {
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let home = temp_home("agent-complete-net");

    let started = std::time::Instant::now();
    let out = keenable(&home, port, &["login", "--complete", "dev_123"]).await;
    assert_eq!(out.status.code(), Some(7), "{}", text(&out.stderr));
    // A few polls, not the code's whole 10-minute lifetime.
    assert!(started.elapsed() < std::time::Duration::from_secs(60));
    let v = json_line(&out);
    assert_eq!(v["error"], "Request failed");
    assert!(v["hint"].is_string(), "{v}");
}

#[tokio::test]
async fn complete_keeps_the_code_when_the_login_service_keeps_failing() {
    let unavailable = r#"{"error":"Service unavailable","type":"api_error","code":"device_login_unavailable","message":"Keenable's login store didn't respond."}"#;
    let (port, stub) = spawn_stub(Stub {
        token: VecDeque::from([(503, unavailable.to_string())]),
        ..Default::default()
    })
    .await;
    let home = temp_home("agent-complete-503");

    let out = keenable(&home, port, &["login", "--complete", "dev_123"]).await;
    // A server error (9), not "get a new code" (1): the code is still valid.
    assert_eq!(out.status.code(), Some(9), "{}", text(&out.stderr));
    let v = json_line(&out);
    assert_eq!(v["code"], "device_login_unavailable");
    let hint = v["hint"].as_str().unwrap();
    assert!(hint.contains("same keenable login --complete"), "{hint}");
    assert!(!hint.contains("--non-interactive"), "{hint}");
    assert!(read_config(&home).get("api_keys").is_none());
    // A few retries, then it gives up.
    assert_eq!(stub.lock().unwrap().seen.len(), 4);
}

#[tokio::test]
async fn non_interactive_exits_with_the_status_code_for_a_missing_endpoint() {
    // A KEENABLE_API_URL with a wrong path prefix: the stub answers 404.
    let (port, _stub) = spawn_stub(Stub::default()).await;
    let home = temp_home("agent-404");

    let out = keenable(&home, port, &["login", "--non-interactive"]).await;
    assert_eq!(out.status.code(), Some(6), "{}", text(&out.stderr));
    assert!(json_line(&out)["error"].is_string());
}
