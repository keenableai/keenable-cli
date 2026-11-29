//! Shared by the stub-API integration tests: a loopback stub of the
//! Keenable API that logs what it receives, and an isolated
//! `KEENABLE_HOME`. Each test crate uses only part of it.
#![allow(dead_code)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

/// One request the stub received: method, path and `X-API-Key`.
#[derive(Clone, Debug)]
pub struct Seen {
    pub method: String,
    pub path: String,
    pub api_key: Option<String>,
}

pub type Log = Arc<Mutex<Vec<Seen>>>;
/// Path → (status, JSON body). Any other path is a 404.
pub type Routes = Arc<HashMap<&'static str, (u16, String)>>;

pub const KEY: &str = "keen_test_0123456789abcdefwxyz";

pub fn user_body() -> String {
    json!({
        "user_id": "usr_123",
        "email": "dev@example.com",
        "display_name": "Ada Lovelace",
        "org_id": "org_456",
        "org_name": "Example Inc"
    })
    .to_string()
}

pub async fn spawn_stub(routes: Vec<(&'static str, u16, String)>) -> (u16, Log) {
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

/// A fresh update-check cache, so commands with human output never look
/// for a release (on GitHub, or through a test proxy).
pub fn seed_update_cache(home: &Path) {
    let keen = home.join(".keenable");
    std::fs::create_dir_all(&keen).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    std::fs::write(
        keen.join(".update_check"),
        format!(r#"{{"last_check":{now},"latest_version":"0.0.0"}}"#),
    )
    .unwrap();
}

/// A fresh `KEENABLE_HOME` (`kn-<prefix>-<name>-…` in the temp dir) with a
/// fresh update-check cache, so the human output never waits on GitHub.
pub fn temp_home(prefix: &str, name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "kn-{prefix}-{name}-{}-{}",
        std::process::id(),
        nanos % 1_000_000_000
    ));
    seed_update_cache(&dir);
    dir
}

pub fn write_config(home: &Path, config: &Value) {
    std::fs::write(home.join(".keenable/config.json"), config.to_string()).unwrap();
}

pub fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// stdout of a `--json` run: one line holding a JSON object.
pub fn json_out(out: &Output) -> Value {
    let stdout = text(&out.stdout);
    assert!(
        stdout.ends_with('\n') && stdout.matches('\n').count() == 1,
        "--json is one line: {stdout:?}"
    );
    serde_json::from_str(&stdout).unwrap()
}
