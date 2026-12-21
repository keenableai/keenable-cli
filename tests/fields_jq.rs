//! `--fields` and `--jq` end to end: the built binary against a loopback stub
//! API (`KEENABLE_API_URL`). No request leaves the machine.

use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

type Log = Arc<Mutex<Vec<String>>>;

const SEARCH: &str = r#"{"query":"rust async","results":[{"url":"https://a.example/","title":"A","snippet":"first","score":0.9},{"url":"https://b.example/","title":"B","snippet":"second","score":0.5}],"usage":{"credits_remaining":41.5}}"#;

/// The canned answer for a request: (status, body).
fn answer(method: &str, path: &str, body: &[u8]) -> (u16, String) {
    match (method, path) {
        ("POST", "/v1/search") => (200, SEARCH.into()),
        ("POST", "/v1/fetch") => {
            let body: Value = serde_json::from_slice(body).unwrap_or_default();
            let urls = body["urls"].as_array().cloned().unwrap_or_default();
            let results: Vec<Value> = urls
                .iter()
                .map(|u| {
                    let u = u.as_str().unwrap_or_default();
                    if u.contains("fail") {
                        json!({"url": u, "error": {"error": "Not found", "status": 404, "type": "target_error", "code": "page_not_found"}})
                    } else {
                        json!({"url": u, "title": format!("T {u}"), "content": "body", "usage": {"credits_remaining": 9}})
                    }
                })
                .collect();
            (200, json!({"results": results}).to_string())
        }
        ("GET", "/v2/monitors") => (
            200,
            r#"{"data":[{"id":"mon_1","name":"one","query":"q1","status":"active"},{"id":"mon_2","name":"two","query":"q2","status":"paused"}],"next_cursor":"cur_2"}"#.into(),
        ),
        ("GET", "/v2/monitors/mon_1") => (
            200,
            r#"{"id":"mon_1","name":"one","query":"q1","status":"active"}"#.into(),
        ),
        _ => (
            429,
            r#"{"error":"Rate limit exceeded","message":"Slow down","type":"rate_limit_error","code":"rate_limited"}"#.into(),
        ),
    }
}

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
    let path = path.split('?').next().unwrap_or_default().to_string();
    let (status, payload) = answer(&method, &path, &body);
    seen.lock().unwrap().push(format!("{method} {path}"));
    let reason = if status == 200 {
        "OK"
    } else {
        "Too Many Requests"
    };
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
        payload.len(),
        payload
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
        "kn-fj-{name}-{}-{}",
        std::process::id(),
        nanos % 1_000_000_000
    ));
    std::fs::create_dir_all(dir.join(".keenable")).unwrap();
    dir
}

/// Run the binary with a key in the environment (direct, no daemon).
async fn keenable(home: &Path, port: u16, args: &[&str]) -> Output {
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_keenable"));
    cmd.args(args)
        .env("KEENABLE_HOME", home)
        .env("KEENABLE_API_URL", format!("http://127.0.0.1:{port}"))
        .env("KEENABLE_API_KEY", "keen_test")
        .env("KEENABLE_APP_TITLE", "keenable-cli-test")
        .stdin(std::process::Stdio::null());
    for var in [
        "KEENABLE_CLIENT_MODEL",
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "all_proxy",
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

fn keys(v: &Value) -> Vec<String> {
    v.as_object().unwrap().keys().cloned().collect()
}

#[tokio::test]
async fn search_fields_keep_only_those_keys_in_each_result() {
    let (port, _) = spawn_stub().await;
    let home = temp_home("sfields");
    let out = keenable(&home, port, &["search", "q", "--fields", "title,url"]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(text(&out.stderr), "");
    let stdout = text(&out.stdout);
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    let data: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(data["query"], "rust async");
    assert_eq!(data["usage"]["credits_remaining"], 41.5);
    for item in data["results"].as_array().unwrap() {
        assert_eq!(keys(item), ["title", "url"]);
    }

    // Repeatable. A field no result has is an error (exit 2) after the
    // output, so a typo in a script never passes.
    let out = keenable(
        &home,
        port,
        &["search", "q", "--fields", "url", "--fields", "nope"],
    )
    .await;
    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stderr));
    assert_eq!(
        text(&out.stderr),
        "error: field \"nope\" is not in any result\n"
    );
    let data: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(data["results"][0], json!({"url": "https://a.example/"}));
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn json_output_is_unchanged_without_the_new_flags() {
    let (port, _) = spawn_stub().await;
    let home = temp_home("plain");
    let out = keenable(&home, port, &["search", "q", "--json"]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), format!("{SEARCH}\n"));
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn jq_prints_strings_raw_one_per_line() {
    let (port, _) = spawn_stub().await;
    let home = temp_home("jq");
    let out = keenable(&home, port, &["search", "q", "--jq", ".results[].url"]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        text(&out.stdout),
        "https://a.example/\nhttps://b.example/\n"
    );

    // Non-strings are compact JSON; --fields applies first.
    let out = keenable(
        &home,
        port,
        &[
            "search",
            "q",
            "--fields",
            "title,score",
            "--jq",
            ".results[0], .usage.credits_remaining, (.results[0] | keys)",
        ],
    )
    .await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        text(&out.stdout),
        "{\"title\":\"A\",\"score\":0.9}\n41.5\n[\"score\",\"title\"]\n"
    );
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn a_bad_filter_or_field_list_sends_no_request() {
    let (port, log) = spawn_stub().await;
    let home = temp_home("bad");
    for args in [
        &["search", "q", "--jq", ".results["][..],
        &["search", "q", "--jq", "nosuchfn"][..],
        &["search", "q", "--fields", "title,,url"][..],
        &["search", "q", "--jq", ".", "-p"][..],
        &["search", "q", "--fields", "url", "-p"][..],
        &["fetch", "https://e.example", "--jq", "{"][..],
        &["monitors", "list", "--jq", ".data[", "--json"][..],
        &["monitors", "--fields", "id", "list", "-p"][..],
        &["monitors", "--jq", ".", "get", "mon_1", "-p"][..],
    ] {
        let out = keenable(&home, port, args).await;
        assert_eq!(
            out.status.code(),
            Some(2),
            "{args:?}: {}",
            text(&out.stderr)
        );
        assert_eq!(text(&out.stdout), "", "{args:?}");
        assert!(text(&out.stderr).contains("error:"), "{args:?}");
    }
    assert!(log.lock().unwrap().is_empty(), "{:?}", log.lock().unwrap());
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn a_jq_runtime_error_exits_1_after_the_earlier_lines() {
    let (port, _) = spawn_stub().await;
    let home = temp_home("jqrt");
    let out = keenable(
        &home,
        port,
        &["search", "q", "--jq", ".query, (.query | keys)"],
    )
    .await;
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(text(&out.stdout), "rust async\n");
    let stderr = text(&out.stderr);
    assert!(stderr.starts_with("error: jq: "), "{stderr}");
    assert_eq!(stderr.lines().count(), 1, "{stderr}");
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn a_jq_error_caused_by_a_field_typo_reports_both_and_exits_2() {
    let (port, _) = spawn_stub().await;
    let home = temp_home("jqtypo");
    let out = keenable(
        &home,
        port,
        &[
            "search",
            "q",
            "--fields",
            "titel",
            "--jq",
            ".results[0].titel[]",
        ],
    )
    .await;
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(text(&out.stdout), "");
    let stderr = text(&out.stderr);
    let lines: Vec<&str> = stderr.lines().collect();
    assert_eq!(lines.len(), 2, "{stderr}");
    assert!(lines[0].starts_with("error: jq: "), "{stderr}");
    assert_eq!(lines[1], "error: field \"titel\" is not in any result");
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn api_errors_print_the_json_error_object_unfiltered() {
    let (port, _) = spawn_stub().await;
    let home = temp_home("err");
    // The stub answers 429 for monitor ids it does not know.
    let out = keenable(
        &home,
        port,
        &["monitors", "get", "mon_x", "--jq", ".id", "--fields", "id"],
    )
    .await;
    assert_eq!(out.status.code(), Some(4), "{}", text(&out.stderr));
    let err: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(err["error"], "Rate limit exceeded");
    assert_eq!(err["code"], "rate_limited");
    assert!(err.get("hint").is_some(), "{err}");
    assert!(text(&out.stderr).starts_with("error: "));
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn fetch_fields_apply_to_the_page_or_to_each_page() {
    let (port, _) = spawn_stub().await;
    let home = temp_home("fetch");
    let out = keenable(
        &home,
        port,
        &["fetch", "https://one.example/", "--fields", "url,title"],
    )
    .await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    let page: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        page,
        json!({"url": "https://one.example/", "title": "T https://one.example/"})
    );

    let out = keenable(
        &home,
        port,
        &[
            "fetch",
            "https://one.example/",
            "https://fail.example/",
            "--fields",
            "url,error",
        ],
    )
    .await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    let data: Value = serde_json::from_slice(&out.stdout).unwrap();
    let results = data["results"].as_array().unwrap();
    assert_eq!(keys(&results[0]), ["url"]);
    assert_eq!(keys(&results[1]), ["url", "error"]);

    let out = keenable(
        &home,
        port,
        &[
            "fetch",
            "https://one.example/",
            "https://two.example/",
            "--jq",
            ".results[].title",
        ],
    )
    .await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        text(&out.stdout),
        "T https://one.example/\nT https://two.example/\n"
    );
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn monitors_fields_apply_to_list_items_or_the_object() {
    let (port, _) = spawn_stub().await;
    let home = temp_home("mon");
    let out = keenable(&home, port, &["monitors", "list", "--fields", "id,status"]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    let data: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        data,
        json!({"data": [{"id": "mon_1", "status": "active"}, {"id": "mon_2", "status": "paused"}], "next_cursor": "cur_2"})
    );

    let out = keenable(
        &home,
        port,
        &["monitors", "--fields", "name", "get", "mon_1"],
    )
    .await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), "{\"name\":\"one\"}\n");

    let out = keenable(&home, port, &["monitors", "list", "--jq", ".data[].id"]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), "mon_1\nmon_2\n");
    std::fs::remove_dir_all(&home).ok();
}
