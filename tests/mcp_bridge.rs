//! `keenable mcp` end to end: the built binary, driven over pipes like an
//! MCP client drives it, against a loopback stub of the hosted MCP server
//! (Streamable HTTP). No request leaves the machine.

mod common;

use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

use common::{KEY, temp_home, text};

/// One request the stub saw.
#[derive(Clone, Debug)]
struct Req {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Value,
}

impl Req {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

type Log = Arc<Mutex<Vec<Req>>>;

const SESSION: &str = "sess-42";
const PROTOCOL: &str = "2025-03-26";

async fn spawn_stub() -> (u16, Log) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let log = Log::default();
    let seen = log.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let seen = seen.clone();
            tokio::spawn(async move {
                let _ = serve(stream, seen).await;
            });
        }
    });
    (port, log)
}

async fn serve(stream: TcpStream, seen: Log) -> std::io::Result<()> {
    let mut stream = BufReader::new(stream);
    let mut line = String::new();
    stream.read_line(&mut line).await?;
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let path = parts.next().unwrap_or_default().to_string();
    let mut headers = Vec::new();
    let mut content_length = 0usize;
    loop {
        line.clear();
        if stream.read_line(&mut line).await? == 0 || line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            let (name, value) = (name.trim().to_string(), value.trim().to_string());
            if name.eq_ignore_ascii_case("content-length") {
                content_length = value.parse().unwrap_or(0);
            }
            headers.push((name, value));
        }
    }
    let mut body = vec![0; content_length];
    stream.read_exact(&mut body).await?;
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let req = Req {
        method,
        path,
        headers,
        body: body.clone(),
    };
    seen.lock().unwrap().push(req.clone());

    let respond = |status: &str, ctype: &str, extra: &str, payload: &str| {
        format!(
            "HTTP/1.1 {status}\r\ncontent-type: {ctype}\r\n{extra}content-length: {}\r\nconnection: close\r\n\r\n{payload}",
            payload.len()
        )
    };
    let id = body["id"].clone();
    let response = if req.method == "DELETE" {
        respond("200 OK", "application/json", "", "")
    } else {
        match (body["method"].as_str(), body["params"]["name"].as_str()) {
            (Some("initialize"), _) => respond(
                "200 OK",
                "application/json",
                &format!("mcp-session-id: {SESSION}\r\n"),
                &json!({"jsonrpc":"2.0","id":id,"result":{"protocolVersion":PROTOCOL,"capabilities":{"tools":{}},"serverInfo":{"name":"stub","version":"1"}}}).to_string(),
            ),
            (Some(m), _) if m.starts_with("notifications/") => {
                "HTTP/1.1 202 Accepted\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_string()
            }
            (Some("tools/list"), _) => {
                // A progress notification, then the answer, then the stream
                // stays open: the bridge must stop reading by itself.
                let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncache-control: no-cache\r\n\r\n";
                let events = format!(
                    "event: message\ndata: {}\n\n: keep-alive\n\ndata: {}\n\n",
                    json!({"jsonrpc":"2.0","method":"notifications/progress","params":{"progress":1}}),
                    json!({"jsonrpc":"2.0","id":id,"result":{"tools":[{"name":"search_web_pages"}]}}),
                );
                stream.get_mut().write_all(head.as_bytes()).await?;
                stream.get_mut().write_all(events.as_bytes()).await?;
                tokio::time::sleep(Duration::from_secs(60)).await;
                return Ok(());
            }
            (Some("tools/call"), Some("server_error")) => respond(
                "500 Internal Server Error",
                "application/json",
                "",
                r#"{"jsonrpc":"2.0","error":{"code":-32603,"message":"Internal server error","data":{"code":"internal_error"}},"id":null}"#,
            ),
            (Some("tools/call"), Some("unauthorized")) => respond(
                "401 Unauthorized",
                "application/json",
                "x-request-id: req_stub\r\n",
                r#"{"error":"requires_auth","message":"Invalid API key","code":"invalid_api_key"}"#,
            ),
            (Some("tools/call"), Some("empty")) => respond("200 OK", "application/json", "", ""),
            // Like the MCP SDK: a message it can't read as JSON-RPC is a 400
            // with a null id.
            (None, _) => respond(
                "400 Bad Request",
                "application/json",
                "",
                r#"{"jsonrpc":"2.0","error":{"code":-32700,"message":"Parse error: Invalid JSON-RPC message"},"id":null}"#,
            ),
            _ => respond(
                "200 OK",
                "application/json",
                "",
                &json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":"ok"}]}}).to_string(),
            ),
        }
    };
    stream.get_mut().write_all(response.as_bytes()).await?;
    stream.get_mut().shutdown().await
}

/// Run `keenable mcp` with `lines` on stdin (then EOF); returns the process
/// output and the JSON lines of its stdout.
async fn run_mcp(
    home: &Path,
    port: u16,
    args: &[&str],
    key_env: Option<&str>,
    lines: &[&str],
) -> (std::process::Output, Vec<Value>) {
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_keenable"));
    cmd.arg("mcp")
        .args(args)
        .env("KEENABLE_HOME", home)
        .env("KEENABLE_API_URL", format!("http://127.0.0.1:{port}"))
        .env("NO_COLOR", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    match key_env {
        Some(key) => cmd.env("KEENABLE_API_KEY", key),
        None => cmd.env_remove("KEENABLE_API_KEY"),
    };
    for var in [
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
    let mut child = cmd.spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let input: String = lines.iter().map(|l| format!("{l}\n")).collect();
    stdin.write_all(input.as_bytes()).await.unwrap();
    drop(stdin);
    let out = tokio::time::timeout(Duration::from_secs(30), child.wait_with_output())
        .await
        .expect("keenable mcp did not exit after stdin closed")
        .unwrap();
    let stdout = text(&out.stdout);
    let messages = stdout
        .lines()
        .map(|l| serde_json::from_str(l).unwrap_or_else(|_| panic!("not JSON: {l:?}")))
        .collect();
    (out, messages)
}

fn by_id(messages: &[Value], id: Value) -> &Value {
    let found: Vec<_> = messages
        .iter()
        .filter(|m| m.get("id") == Some(&id))
        .collect();
    assert_eq!(found.len(), 1, "one answer to {id}: {messages:?}");
    found[0]
}

const INIT: &str = r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#;
const INITIALIZED: &str = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
const LIST: &str = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;

#[tokio::test]
async fn keyed_session_round_trip() {
    let (port, log) = spawn_stub().await;
    let home = temp_home("mcp", "keyed");
    let call = |id: u32, name: &str| {
        json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":{}}})
            .to_string()
    };
    let lines = [
        INIT.to_string(),
        INITIALIZED.to_string(),
        String::new(),
        LIST.to_string(),
        call(2, "search_web_pages"),
        call(3, "server_error"),
        call(4, "unauthorized"),
        call(5, "empty"),
        r#"{"jsonrpc":"2.0","id":6}"#.to_string(),
        "{not json".to_string(),
    ];
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let (out, messages) = run_mcp(&home, port, &[], Some(KEY), &lines).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    // Without -v nothing at all on stderr.
    assert_eq!(text(&out.stderr), "");
    common::assert_key_hidden(&out);

    assert_eq!(
        by_id(&messages, json!(0))["result"]["protocolVersion"],
        PROTOCOL
    );
    assert_eq!(
        by_id(&messages, json!(1))["result"]["tools"][0]["name"],
        "search_web_pages"
    );
    // The SSE notification before the answer passes through too.
    assert!(
        messages
            .iter()
            .any(|m| m["method"] == "notifications/progress")
    );
    assert_eq!(
        by_id(&messages, json!(2))["result"]["content"][0]["text"],
        "ok"
    );
    // A JSON-RPC error body passes through, with the request's id.
    let e3 = by_id(&messages, json!(3));
    assert_eq!(e3["error"]["code"], -32603);
    assert_eq!(e3["error"]["data"]["code"], "internal_error");
    // A flat API error becomes a JSON-RPC error with the CLI's error object.
    let e4 = by_id(&messages, json!(4));
    assert_eq!(e4["error"]["code"], -32000);
    assert_eq!(e4["error"]["data"]["http_status"], 401);
    assert_eq!(e4["error"]["data"]["code"], "invalid_api_key");
    assert_eq!(e4["error"]["data"]["request_id"], "req_stub");
    assert!(
        e4["error"]["data"]["hint"]
            .as_str()
            .unwrap()
            .contains("keenable login")
    );
    // A 200 without a body still answers the request.
    assert_eq!(by_id(&messages, json!(5))["error"]["code"], -32000);
    // An id without a method: the server's null-id error, with that id.
    assert_eq!(by_id(&messages, json!(6))["error"]["code"], -32700);
    // A line that isn't JSON: a parse error with a null id.
    assert_eq!(by_id(&messages, Value::Null)["error"]["code"], -32700);
    // Nothing answers the notification; one line per message.
    assert_eq!(messages.len(), 9, "{messages:?}");

    let log = log.lock().unwrap().clone();
    let posts: Vec<&Req> = log.iter().filter(|r| r.method == "POST").collect();
    assert_eq!(posts.len(), 8);
    for req in &posts {
        assert_eq!(req.path, "/mcp");
        assert_eq!(req.header("x-api-key"), Some(KEY));
        assert_eq!(
            req.header("accept"),
            Some("application/json, text/event-stream")
        );
        assert_eq!(req.header("content-type"), Some("application/json"));
        if req.body["method"] == "initialize" {
            assert_eq!(req.header("mcp-session-id"), None);
            assert_eq!(req.header("mcp-protocol-version"), None);
        } else {
            assert_eq!(req.header("mcp-session-id"), Some(SESSION), "{req:?}");
            assert_eq!(
                req.header("mcp-protocol-version"),
                Some(PROTOCOL),
                "{req:?}"
            );
        }
    }
    // initialize went first; the session was ended last, once.
    assert_eq!(posts[0].body["method"], "initialize");
    let deletes: Vec<&Req> = log.iter().filter(|r| r.method == "DELETE").collect();
    assert_eq!(deletes.len(), 1);
    assert_eq!(deletes[0].header("mcp-session-id"), Some(SESSION));
    assert_eq!(deletes[0].header("x-api-key"), Some(KEY));
    assert_eq!(log.last().unwrap().method, "DELETE");
}

#[tokio::test]
async fn keyless_uses_mcp_public_and_logs_only_with_verbose() {
    let (port, log) = spawn_stub().await;
    let home = temp_home("mcp", "keyless");
    let (out, messages) = run_mcp(&home, port, &["-v"], None, &[INIT, LIST]).await;
    assert!(out.status.success());
    // initialize, the SSE progress notification and tools/list.
    assert_eq!(messages.len(), 3, "{messages:?}");
    let stderr = text(&out.stderr);
    assert!(stderr.contains("keyless"), "{stderr}");
    assert!(stderr.contains("tools/list: HTTP 200"), "{stderr}");
    let log = log.lock().unwrap();
    assert!(
        log.iter()
            .filter(|r| r.method == "POST")
            .all(|r| r.path == "/mcp-public" && r.header("x-api-key").is_none())
    );
}

#[tokio::test]
async fn unreachable_server_answers_each_request() {
    // A port nothing listens on.
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let home = temp_home("mcp", "down");
    let (out, messages) = run_mcp(&home, port, &[], Some(KEY), &[INIT, INITIALIZED, LIST]).await;
    assert!(out.status.success());
    assert_eq!(messages.len(), 2, "{messages:?}");
    for id in [0, 1] {
        let e = by_id(&messages, json!(id));
        assert_eq!(e["error"]["code"], -32000);
        assert_eq!(e["error"]["data"]["error"], "Request failed");
        assert!(e["error"]["data"]["cause"].is_string(), "{e}");
    }
}

#[tokio::test]
async fn blank_api_key_flag_exits_before_reading() {
    let (port, log) = spawn_stub().await;
    let home = temp_home("mcp", "blank");
    let (out, messages) = run_mcp(&home, port, &["--api-key", " "], None, &[INIT]).await;
    assert_eq!(out.status.code(), Some(1));
    assert!(messages.is_empty());
    assert!(text(&out.stderr).contains("Empty API key"));
    assert!(log.lock().unwrap().is_empty());
}
