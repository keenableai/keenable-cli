//! The headless environment switches, end to end: `KEENABLE_NON_INTERACTIVE`
//! (a plain `keenable login` runs as `login --non-interactive`) and
//! `KEENABLE_YES` (acts as `--yes` for `monitors delete`). The built binary
//! runs against a loopback stub API; no request leaves the machine.
//! `configure-mcp` and `reset` under `KEENABLE_YES` are local file work and
//! covered by the e2e suite (tests/e2e/test_configure_mcp.py, test_reset.py).

use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

/// Every request the stub received: method and path.
type Log = Arc<Mutex<Vec<(String, String)>>>;

async fn spawn_stub() -> (u16, Log) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let log = Log::default();
    let seen = log.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let seen = seen.clone();
            tokio::spawn(async move {
                let _ = serve(stream, port, seen).await;
            });
        }
    });
    (port, log)
}

async fn serve(stream: TcpStream, port: u16, seen: Log) -> std::io::Result<()> {
    let mut stream = BufReader::new(stream);
    let mut line = String::new();
    stream.read_line(&mut line).await?;
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let path = parts.next().unwrap_or_default().to_string();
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
    seen.lock().unwrap().push((method.clone(), path.clone()));

    let (status, payload) = match (method.as_str(), path.as_str()) {
        ("POST", "/v1/auth/agent/code") => (
            200,
            serde_json::json!({
                "device_code": "dev_123",
                "user_code": "ABCD-EFGH",
                "verification_uri": format!("http://127.0.0.1:{port}/link"),
                "expires_in": 600,
                "interval": 5,
            })
            .to_string(),
        ),
        ("DELETE", "/v1/monitors/mon_1") => (
            200,
            r#"{"id":"mon_1","object":"monitor","deleted":true}"#.to_string(),
        ),
        _ => (404, r#"{"error":"Not found"}"#.to_string()),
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

/// Run the binary with stdin closed (no terminal) and only the given
/// switches set.
async fn keenable(home: &Path, port: u16, args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_keenable"));
    cmd.args(args)
        .env("KEENABLE_HOME", home)
        .env("KEENABLE_API_URL", format!("http://127.0.0.1:{port}"))
        .env("KEENABLE_APP_TITLE", "keenable-cli-test")
        .stdin(std::process::Stdio::null());
    for var in [
        "KEENABLE_API_KEY",
        "KEENABLE_YES",
        "KEENABLE_NON_INTERACTIVE",
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "all_proxy",
    ] {
        cmd.env_remove(var);
    }
    cmd.envs(envs.iter().copied());
    tokio::time::timeout(std::time::Duration::from_secs(60), cmd.output())
        .await
        .expect("keenable timed out")
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[tokio::test]
async fn keenable_non_interactive_makes_plain_login_print_the_handshake() {
    let (port, seen) = spawn_stub().await;
    let home = temp_home("env-login");

    let out = keenable(
        &home,
        port,
        &["login"],
        &[("KEENABLE_NON_INTERACTIVE", "True")],
    )
    .await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let stdout = text(&out.stdout);
    assert_eq!(stdout.lines().count(), 1, "stdout: {stdout:?}");
    let v: serde_json::Value = serde_json::from_str(stdout.trim_end()).unwrap();
    assert_eq!(v["verification_code"], "ABCD-EFGH");
    assert_eq!(
        v["next_step"],
        serde_json::json!(["keenable", "login", "--complete", "dev_123"])
    );

    // Step 1 only: one code request, no polling, nothing saved.
    let seen = seen.lock().unwrap().clone();
    assert_eq!(
        seen,
        vec![("POST".to_string(), "/v1/auth/agent/code".to_string())]
    );
    assert!(!home.join(".keenable/config.json").exists());
}

#[tokio::test]
async fn keenable_non_interactive_leaves_login_api_key_alone() {
    // --api-key is already non-interactive: it saves the key (here: fails
    // its validation against the stub) and never asks for a device code.
    let (port, seen) = spawn_stub().await;
    let home = temp_home("env-login-key");

    let out = keenable(
        &home,
        port,
        &["login", "--api-key", "keen_test"],
        &[("KEENABLE_NON_INTERACTIVE", "1")],
    )
    .await;
    assert!(out.stdout.is_empty(), "stdout: {}", text(&out.stdout));
    let seen = seen.lock().unwrap().clone();
    assert!(
        seen.iter().all(|(_, path)| path != "/v1/auth/agent/code"),
        "{seen:?}"
    );
}

#[tokio::test]
async fn keenable_yes_deletes_a_monitor_without_asking() {
    let (port, seen) = spawn_stub().await;
    let home = temp_home("env-delete");

    let out = keenable(
        &home,
        port,
        &["monitors", "delete", "mon_1"],
        &[("KEENABLE_API_KEY", "keen_test"), ("KEENABLE_YES", "yes")],
    )
    .await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(
        text(&out.stdout).contains("deleted: true"),
        "{}",
        text(&out.stdout)
    );
    let seen = seen.lock().unwrap().clone();
    assert_eq!(
        seen,
        vec![("DELETE".to_string(), "/v1/monitors/mon_1".to_string())]
    );
}

#[tokio::test]
async fn monitors_delete_without_a_terminal_still_refuses_when_keenable_yes_is_off() {
    let (port, seen) = spawn_stub().await;
    let home = temp_home("env-delete-off");

    for (value, warns) in [("0", false), ("", false), ("maybe", true)] {
        let out = keenable(
            &home,
            port,
            &["monitors", "delete", "mon_1"],
            &[("KEENABLE_API_KEY", "keen_test"), ("KEENABLE_YES", value)],
        )
        .await;
        assert_eq!(
            out.status.code(),
            Some(1),
            "{value:?}: {}",
            text(&out.stderr)
        );
        let stdout = text(&out.stdout);
        assert!(stdout.contains("Confirmation required"), "{stdout}");
        assert!(stdout.contains("KEENABLE_YES=1"), "{stdout}");
        let stderr = text(&out.stderr);
        assert_eq!(
            stderr.contains("warning: ignoring KEENABLE_YES=\"maybe\""),
            warns,
            "{value:?}: {stderr}"
        );
    }
    assert!(seen.lock().unwrap().is_empty());
}
