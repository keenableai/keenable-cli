//! `keenable feedback` end to end: the built binary against a loopback stub
//! of `POST /v1/feedback`. Checks the body and headers it sends and how it
//! prints the answer and the errors. No request leaves the machine.

mod common;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

use common::{KEY, json_out, run_keenable, temp_home, text};

/// One request the stub received.
#[derive(Clone, Debug)]
struct Seen {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Option<Value>,
}

type Log = Arc<Mutex<Vec<Seen>>>;

/// Answer every request with `status` and `body`; returns the base URL.
async fn stub(status: u16, body: Value) -> (String, Log) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let log = Log::default();
    let seen = log.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (seen, body) = (seen.clone(), body.clone());
            tokio::spawn(async move {
                let _ = serve(stream, seen, status, body).await;
            });
        }
    });
    (format!("http://127.0.0.1:{port}"), log)
}

async fn serve(stream: TcpStream, seen: Log, status: u16, payload: Value) -> std::io::Result<()> {
    let mut stream = BufReader::new(stream);
    let mut line = String::new();
    stream.read_line(&mut line).await?;
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let path = parts.next().unwrap_or_default().to_string();
    let mut headers = HashMap::new();
    loop {
        line.clear();
        if stream.read_line(&mut line).await? == 0 || line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    let len = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut raw = vec![0; len];
    stream.read_exact(&mut raw).await?;
    seen.lock().unwrap().push(Seen {
        method,
        path,
        headers,
        body: serde_json::from_slice(&raw).ok(),
    });
    let payload = payload.to_string();
    let response = format!(
        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\nx-request-id: req_stub\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{payload}",
        payload.len()
    );
    stream.get_mut().write_all(response.as_bytes()).await?;
    stream.get_mut().shutdown().await
}

const ACCEPTED: &str = "fbk_tide-pear-lunar-bolt-moss-ink-dove-elm";

fn accepted() -> Value {
    json!({"id": ACCEPTED})
}

#[tokio::test]
async fn keyed_search_feedback_posts_the_body_and_prints_the_id() {
    let (base, log) = stub(202, accepted()).await;
    let home = temp_home("feedback", "keyed");
    let out = run_keenable(
        &home,
        &base,
        &[
            "feedback",
            "--search",
            "srh_pawn-sip-vector-sad-agua-bower-low-kou",
            "--negative",
            "--result",
            "srh_pawn-sip-vector-sad-agua-bower-low-kou.1:-",
            "--result",
            "srh_pawn-sip-vector-sad-agua-bower-low-kou.3:+",
            "--comment",
            "Asked for the last 7 days; #1 is from 2025.",
        ],
        Some(KEY),
        &[],
    )
    .await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), format!("id: {ACCEPTED}\n"));
    let seen = log.lock().unwrap().clone();
    assert_eq!(seen.len(), 1, "{seen:?}");
    let req = &seen[0];
    assert_eq!(
        (req.method.as_str(), req.path.as_str()),
        ("POST", "/v1/feedback")
    );
    assert_eq!(req.headers.get("x-api-key").map(String::as_str), Some(KEY));
    assert!(
        req.headers
            .get("user-agent")
            .is_some_and(|ua| ua.starts_with("keenable-cli/")),
        "{req:?}"
    );
    assert_eq!(
        req.body,
        Some(json!({
            "target": {"type": "search", "id": "srh_pawn-sip-vector-sad-agua-bower-low-kou"},
            "rating": "negative",
            "results": [
                {"id": "srh_pawn-sip-vector-sad-agua-bower-low-kou.1", "rating": "negative"},
                {"id": "srh_pawn-sip-vector-sad-agua-bower-low-kou.3", "rating": "positive"}
            ],
            "comment": "Asked for the last 7 days; #1 is from 2025."
        }))
    );
    let _ = std::fs::remove_dir_all(home);
}

#[tokio::test]
async fn keyless_feedback_sends_no_key_and_jq_prints_the_bare_id() {
    let (base, log) = stub(202, accepted()).await;
    let home = temp_home("feedback", "keyless");
    let out = run_keenable(
        &home,
        &base,
        &[
            "feedback",
            "--session",
            "run-42",
            "--positive",
            "--jq",
            ".id",
        ],
        None,
        &[],
    )
    .await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), format!("{ACCEPTED}\n"));
    let seen = log.lock().unwrap().clone();
    let req = &seen[0];
    assert!(!req.headers.contains_key("x-api-key"), "{req:?}");
    assert!(req.headers.contains_key("x-keenable-title"), "{req:?}");
    assert_eq!(
        req.body,
        Some(json!({"target": {"type": "session", "id": "run-42"}, "rating": "positive"}))
    );
    let _ = std::fs::remove_dir_all(home);
}

#[tokio::test]
async fn pretty_prints_the_id_on_stdout() {
    let (base, _log) = stub(202, accepted()).await;
    let home = temp_home("feedback", "pretty");
    let out = run_keenable(
        &home,
        &base,
        &["feedback", "--monitor", "mon_1", "--positive", "-p"],
        Some(KEY),
        &[],
    )
    .await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(
        text(&out.stdout).contains(&format!("Feedback sent: {ACCEPTED}")),
        "{}",
        text(&out.stdout)
    );
    let _ = std::fs::remove_dir_all(home);
}

#[tokio::test]
async fn a_delivery_that_is_not_yours_exits_8_with_a_cli_hint() {
    let (base, _log) = stub(
        404,
        json!({
            "error": "Not found",
            "type": "invalid_request_error",
            "code": "feedback_target_not_found",
            "message": "No delivery dlv_9 for this caller.",
            "fix": "Check the id and retry."
        }),
    )
    .await;
    let home = temp_home("feedback", "notfound");
    let out = run_keenable(
        &home,
        &base,
        &["feedback", "--delivery", "dlv_9", "--negative", "--json"],
        Some(KEY),
        &[],
    )
    .await;
    assert_eq!(out.status.code(), Some(8), "{}", text(&out.stderr));
    let err = json_out(&out);
    assert_eq!(err["code"], "feedback_target_not_found");
    assert!(
        err["hint"]
            .as_str()
            .is_some_and(|h| h.contains("keenable monitors list")),
        "{err}"
    );
    assert_eq!(err["request_id"], "req_stub");
    assert!(
        text(&out.stderr).starts_with("error: "),
        "{}",
        text(&out.stderr)
    );
    let _ = std::fs::remove_dir_all(home);
}

#[tokio::test]
async fn zero_data_retention_refusal_shows_the_server_fix_not_the_key_hint() {
    let fix = "Feedback isn't stored for zero-data-retention calls. Stop sending feedback for this session.";
    let (base, _log) = stub(
        403,
        json!({
            "error": "Feedback not supported",
            "type": "permission_error",
            "code": "feedback_zdr_unsupported",
            "message": "This organization does not store content.",
            "fix": fix
        }),
    )
    .await;
    let home = temp_home("feedback", "zdr");
    let out = run_keenable(
        &home,
        &base,
        &["feedback", "--session", "s1", "--positive", "--json"],
        Some(KEY),
        &[],
    )
    .await;
    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stderr));
    let err = json_out(&out);
    assert_eq!(err["hint"], fix, "{err}");
    let _ = std::fs::remove_dir_all(home);
}

#[tokio::test]
async fn usage_errors_exit_2_before_any_request() {
    let (base, log) = stub(202, accepted()).await;
    let home = temp_home("feedback", "usage");
    for args in [
        &["feedback", "--positive"][..],
        &["feedback", "--search", "a"],
        &["feedback", "--search", "a", "--fetch", "b", "--positive"],
        &["feedback", "--search", "a", "--positive", "--negative"],
        &["feedback", "--search", "a", "--positive", "--result", "2"],
        &["feedback", "--search", "a", "--positive", "--result", ":+"],
        &["feedback", "--search", "a", "--positive", "-p", "--json"],
    ] {
        let out = run_keenable(&home, &base, args, Some(KEY), &[]).await;
        assert_eq!(
            out.status.code(),
            Some(2),
            "{args:?}: {}",
            text(&out.stderr)
        );
    }
    assert!(log.lock().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(home);
}
