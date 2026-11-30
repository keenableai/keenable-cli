//! `search --batch` / `--jsonl`, the joined-stdin warning, `fetch --jsonl`
//! and keyless multi-URL fetch, end to end: the built binary against a
//! loopback stub API that answers each request from its body. No request
//! leaves the machine.

use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

/// One request the stub received.
#[derive(Clone, Debug)]
struct Seen {
    path: String,
    body: Value,
    keyed: bool,
}

#[derive(Default)]
struct Stub {
    seen: Mutex<Vec<Seen>>,
    in_flight: AtomicUsize,
    most_in_flight: AtomicUsize,
}

/// The answer to one request, from its path and body:
/// - search: a query containing "bad" is a 400, "slow" waits 300ms first,
///   "ratelimit" is a 429; anything else is one result naming the query;
/// - fetch: one entry per URL, a URL containing "missing" is that page's 404.
fn answer(path: &str, body: &Value) -> (u16, Value) {
    if path.starts_with("/v1/search") {
        let q = body["query"].as_str().unwrap_or_default();
        if q.contains("bad") {
            return (
                400,
                json!({"error": "Invalid request", "message": "bad query", "type": "invalid_request_error", "code": "invalid_parameter"}),
            );
        }
        if q.contains("ratelimit") {
            return (
                429,
                json!({"error": "Rate limited", "type": "rate_limit_error", "code": "rate_limit_per_second"}),
            );
        }
        return (
            200,
            json!({"query": q, "results": [{"title": format!("T {q}"), "url": format!("https://stub.example/{}", q.replace(' ', "-")), "snippet": "s"}]}),
        );
    }
    if path.starts_with("/v1/fetch") {
        let results: Vec<Value> = body["urls"]
            .as_array()
            .unwrap()
            .iter()
            .map(|u| {
                let url = u.as_str().unwrap();
                if url.contains("missing") {
                    json!({"url": url, "error": {"status": 404, "error": "Page not found", "type": "target_error", "code": "target_not_found"}})
                } else {
                    json!({"url": url, "title": "Page", "content": format!("content of {url}")})
                }
            })
            .collect();
        return (200, json!({ "results": results }));
    }
    (404, json!({"error": "Not found"}))
}

async fn spawn_stub() -> (u16, Arc<Stub>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let stub = Arc::new(Stub::default());
    let shared = stub.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let stub = shared.clone();
            tokio::spawn(async move {
                let _ = serve(stream, stub).await;
            });
        }
    });
    (port, stub)
}

async fn serve(stream: TcpStream, stub: Arc<Stub>) -> std::io::Result<()> {
    let mut stream = BufReader::new(stream);
    loop {
        let mut line = String::new();
        if stream.read_line(&mut line).await? == 0 {
            return Ok(());
        }
        let path = line
            .split_whitespace()
            .nth(1)
            .unwrap_or_default()
            .to_string();
        let (mut content_length, mut keyed) = (0usize, false);
        loop {
            line.clear();
            if stream.read_line(&mut line).await? == 0 || line == "\r\n" {
                break;
            }
            if let Some((name, value)) = line.split_once(':') {
                if name.eq_ignore_ascii_case("content-length") {
                    content_length = value.trim().parse().unwrap_or(0);
                } else if name.eq_ignore_ascii_case("x-api-key") {
                    keyed = !value.trim().is_empty();
                }
            }
        }
        let mut raw = vec![0; content_length];
        stream.read_exact(&mut raw).await?;
        let body: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
        stub.seen.lock().unwrap().push(Seen {
            path: path.clone(),
            body: body.clone(),
            keyed,
        });
        let now = stub.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        stub.most_in_flight.fetch_max(now, Ordering::SeqCst);
        if body["query"].as_str().is_some_and(|q| q.contains("slow")) {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        } else {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        stub.in_flight.fetch_sub(1, Ordering::SeqCst);
        let (status, payload) = answer(&path, &body);
        let payload = payload.to_string();
        let response = format!(
            "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{payload}",
            payload.len()
        );
        stream.get_mut().write_all(response.as_bytes()).await?;
    }
}

/// A fresh `KEENABLE_HOME` under /tmp on Unix (the daemon socket path must
/// stay short), with a fresh update-check cache.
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
        "kn-b-{name}-{}-{}",
        std::process::id(),
        nanos % 1_000_000_000
    ));
    std::fs::create_dir_all(dir.join(".keenable")).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    std::fs::write(
        dir.join(".keenable/.update_check"),
        json!({"last_check": now, "latest_version": "0.0.0", "fetched": true}).to_string(),
    )
    .unwrap();
    dir
}

/// Run the binary against the stub, with `stdin` piped in (or none).
async fn keenable(home: &Path, port: u16, args: &[&str], stdin: Option<&str>) -> Output {
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_keenable"));
    cmd.args(args)
        .env("KEENABLE_HOME", home)
        .env("KEENABLE_API_URL", format!("http://127.0.0.1:{port}"))
        .env("KEENABLE_APP_TITLE", "keenable-cli-test")
        .env("NO_COLOR", "1")
        .env("NO_PROXY", "127.0.0.1,localhost")
        .env("no_proxy", "127.0.0.1,localhost")
        .stdin(if stdin.is_some() {
            std::process::Stdio::piped()
        } else {
            std::process::Stdio::null()
        })
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    for var in [
        "KEENABLE_API_KEY",
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "all_proxy",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        "CLICOLOR_FORCE",
    ] {
        cmd.env_remove(var);
    }
    let mut child = cmd.spawn().unwrap();
    if let Some(text) = stdin {
        let mut pipe = child.stdin.take().unwrap();
        pipe.write_all(text.as_bytes()).await.unwrap();
        drop(pipe);
    }
    tokio::time::timeout(std::time::Duration::from_secs(60), child.wait_with_output())
        .await
        .expect("keenable timed out")
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// stdout as JSON Lines: one object per line.
fn lines(out: &Output) -> Vec<Value> {
    text(&out.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{l:?}: {e}")))
        .collect()
}

const KEY: [&str; 2] = ["--api-key", "keen_test"];

#[tokio::test]
async fn batch_prints_one_line_per_query_in_input_order() {
    let (port, stub) = spawn_stub().await;
    let home = temp_home("order");
    // The slow first query finishes last, yet prints first.
    let out = keenable(
        &home,
        port,
        &[
            "search", "--batch", "slow one", "two", "three", KEY[0], KEY[1],
        ],
        None,
    )
    .await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let got = lines(&out);
    let queries: Vec<&str> = got.iter().map(|l| l["query"].as_str().unwrap()).collect();
    assert_eq!(queries, ["slow one", "two", "three"]);
    assert_eq!(got[1]["results"][0]["url"], "https://stub.example/two");
    // `query` comes first on each line.
    assert!(
        text(&out.stdout)
            .lines()
            .all(|l| l.starts_with("{\"query\":"))
    );
    assert_eq!(stub.seen.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn batch_runs_at_most_four_searches_at_once() {
    let (port, stub) = spawn_stub().await;
    let home = temp_home("bound");
    let queries: Vec<String> = (0..10).map(|i| format!("slow {i}")).collect();
    let mut args = vec!["search", "--batch"];
    args.extend(queries.iter().map(String::as_str));
    args.extend(KEY);
    let out = keenable(&home, port, &args, None).await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(lines(&out).len(), 10);
    let most = stub.most_in_flight.load(Ordering::SeqCst);
    assert!((2..=4).contains(&most), "in flight at once: {most}");
}

#[tokio::test]
async fn a_failed_query_is_an_error_line_and_the_run_still_succeeds() {
    let (port, _stub) = spawn_stub().await;
    let home = temp_home("partial");
    let out = keenable(
        &home,
        port,
        &["search", "--batch", "good", "bad one", KEY[0], KEY[1]],
        None,
    )
    .await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let got = lines(&out);
    assert_eq!(got[0]["query"], "good");
    assert_eq!(got[1]["query"], "bad one");
    assert_eq!(got[1]["error"]["error"], "Invalid request");
    assert_eq!(got[1]["error"]["code"], "invalid_parameter");
    assert!(got[1]["error"]["hint"].is_string());
    let stderr = text(&out.stderr);
    assert!(
        stderr.contains("error: \"bad one\": Invalid request"),
        "{stderr}"
    );
}

#[tokio::test]
async fn when_every_query_fails_the_most_common_exit_code_wins() {
    let (port, _stub) = spawn_stub().await;
    let home = temp_home("allfail");
    let out = keenable(
        &home,
        port,
        &[
            "search",
            "--batch",
            "bad 1",
            "ratelimit",
            "bad 2",
            "--retries",
            "0",
            KEY[0],
            KEY[1],
        ],
        None,
    )
    .await;
    assert_eq!(out.status.code(), Some(8), "{}", text(&out.stderr));
    assert_eq!(lines(&out).len(), 3);
    assert!(text(&out.stderr).contains("error: all 3 queries failed"));
}

#[tokio::test]
async fn batch_reads_one_query_per_line_from_stdin() {
    let (port, stub) = spawn_stub().await;
    let home = temp_home("stdin");
    let out = keenable(
        &home,
        port,
        &["search", "--batch", "first", "-", KEY[0], KEY[1]],
        Some("alpha\n\n# skipped\n  beta  \n"),
    )
    .await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let queries: Vec<Value> = lines(&out).iter().map(|l| l["query"].clone()).collect();
    assert_eq!(queries, [json!("first"), json!("alpha"), json!("beta")]);
    assert_eq!(stub.seen.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn fields_and_jq_apply_to_each_line_but_never_to_errors() {
    let (port, _stub) = spawn_stub().await;
    let home = temp_home("fields");
    let out = keenable(
        &home,
        port,
        &[
            "search", "--batch", "one", "bad", "--fields", "url,nope", KEY[0], KEY[1],
        ],
        None,
    )
    .await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let got = lines(&out);
    assert_eq!(
        got[0],
        json!({"query": "one", "results": [{"url": "https://stub.example/one"}]})
    );
    assert_eq!(got[1]["error"]["error"], "Invalid request");
    let stderr = text(&out.stderr);
    assert_eq!(
        stderr
            .matches("field \"nope\" is not in any result")
            .count(),
        1,
        "{stderr}"
    );

    let out = keenable(
        &home,
        port,
        &[
            "search",
            "--batch",
            "a",
            "b",
            "--jq",
            ".results[].url",
            KEY[0],
            KEY[1],
        ],
        None,
    )
    .await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(
        text(&out.stdout),
        "https://stub.example/a\nhttps://stub.example/b\n"
    );
}

#[tokio::test]
async fn pretty_batch_labels_each_query() {
    let (port, _stub) = spawn_stub().await;
    let home = temp_home("pretty");
    let out = keenable(
        &home,
        port,
        &["search", "--batch", "one", "bad", "-p", KEY[0], KEY[1]],
        None,
    )
    .await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let stdout = text(&out.stdout);
    assert!(stdout.contains("[1/2] \"one\""), "{stdout}");
    assert!(stdout.contains("T one"), "{stdout}");
    assert!(stdout.contains("[2/2] \"bad\""), "{stdout}");
    assert!(stdout.contains("failed (invalid_parameter)"), "{stdout}");
    assert!(text(&out.stderr).contains("keenable search --batch (2 queries)"));
}

#[tokio::test]
async fn jsonl_without_batch_is_one_line_for_the_one_query() {
    let (port, _stub) = spawn_stub().await;
    let home = temp_home("jsonl1");
    let out = keenable(
        &home,
        port,
        &["search", "rust", "--jsonl", KEY[0], KEY[1]],
        None,
    )
    .await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let got = lines(&out);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0]["query"], "rust");

    let out = keenable(
        &home,
        port,
        &["search", "bad", "--jsonl", KEY[0], KEY[1]],
        None,
    )
    .await;
    assert_eq!(out.status.code(), Some(8));
    assert_eq!(lines(&out)[0]["error"]["error"], "Invalid request");
}

#[tokio::test]
async fn usage_errors_need_no_request() {
    let (port, stub) = spawn_stub().await;
    let home = temp_home("usage");
    for (args, needle) in [
        (vec!["search", "a", "b"], "pass --batch"),
        (
            vec!["search", "--batch", "-", "-"],
            "can be given only once",
        ),
        (vec!["search", "a", "--jsonl", "-p"], "cannot be used with"),
        (
            vec!["fetch", "https://a.com", "--jsonl", "-p"],
            "cannot be used with",
        ),
    ] {
        let out = keenable(&home, port, &args, None).await;
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(
            text(&out.stderr).contains(needle),
            "{args:?}: {}",
            text(&out.stderr)
        );
    }
    let many: Vec<String> = (0..101).map(|i| format!("q{i}")).collect();
    let mut args = vec!["search", "--batch"];
    args.extend(many.iter().map(String::as_str));
    let out = keenable(&home, port, &args, None).await;
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains("at most 100"));
    assert!(stub.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn joined_stdin_lines_warn_and_still_search_once() {
    let (port, stub) = spawn_stub().await;
    let home = temp_home("joined");
    let out = keenable(
        &home,
        port,
        &["search", "-", "--json", KEY[0], KEY[1]],
        Some("rust\n\nasync\n"),
    )
    .await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains(
            "warning: 2 lines on stdin were joined into one query; use --batch to run one search per line"
        ),
        "{}",
        text(&out.stderr)
    );
    let seen = stub.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].body["query"], "rust async");

    let out = keenable(
        &home,
        port,
        &["search", "-", KEY[0], KEY[1]],
        Some("one line\n"),
    )
    .await;
    assert_eq!(out.status.code(), Some(0));
    assert!(!text(&out.stderr).contains("joined"));
}

#[tokio::test]
async fn fetch_jsonl_prints_one_line_per_url() {
    let (port, stub) = spawn_stub().await;
    let home = temp_home("fjsonl");
    let out = keenable(
        &home,
        port,
        &[
            "fetch",
            "https://a.example/",
            "https://missing.example/",
            "--jsonl",
            KEY[0],
            KEY[1],
        ],
        None,
    )
    .await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let got = lines(&out);
    assert_eq!(got.len(), 2);
    assert_eq!(got[0]["url"], "https://a.example/");
    assert_eq!(got[0]["content"], "content of https://a.example/");
    assert_eq!(got[1]["error"]["code"], "target_not_found");
    assert_eq!(stub.seen.lock().unwrap().len(), 1, "one call for both URLs");

    // --fields applies to pages; a failed entry is printed whole.
    let out = keenable(
        &home,
        port,
        &[
            "fetch",
            "https://a.example/",
            "https://missing.example/",
            "--jsonl",
            "--fields",
            "url",
            KEY[0],
            KEY[1],
        ],
        None,
    )
    .await;
    let got = lines(&out);
    assert_eq!(got[0], json!({"url": "https://a.example/"}));
    assert_eq!(got[1]["error"]["code"], "target_not_found");

    // Every URL failed: exit with the page errors' code.
    let out = keenable(
        &home,
        port,
        &[
            "fetch",
            "https://missing.example/1",
            "https://missing.example/2",
            "--jsonl",
            KEY[0],
            KEY[1],
        ],
        None,
    )
    .await;
    assert_eq!(out.status.code(), Some(6));
    assert_eq!(lines(&out).len(), 2);
}

#[tokio::test]
async fn keyless_fetch_sends_up_to_20_urls_in_one_public_call() {
    let (port, stub) = spawn_stub().await;
    let home = temp_home("keyless");
    let urls: Vec<String> = (0..20).map(|i| format!("https://e.example/{i}")).collect();
    let mut args = vec!["fetch", "--json"];
    args.extend(urls.iter().map(String::as_str));
    let out = keenable(&home, port, &args, None).await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let data: Value = serde_json::from_str(&text(&out.stdout)).unwrap();
    assert_eq!(data["results"].as_array().unwrap().len(), 20);
    let seen = stub.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].path, "/v1/fetch/public");
    assert!(!seen[0].keyed);
    assert_eq!(seen[0].body["urls"], json!(urls));

    // 21 is over the 20-URL limit, keyed or not: refused before any request.
    let mut args = args.clone();
    args.push("https://e.example/20");
    let out = keenable(&home, port, &args, None).await;
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(stub.seen.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn keyless_multi_url_fetch_reports_each_page_like_the_keyed_one() {
    let (port, _stub) = spawn_stub().await;
    let home = temp_home("keylessmix");
    let out = keenable(
        &home,
        port,
        &[
            "fetch",
            "https://a.example/",
            "https://missing.example/",
            "-p",
        ],
        None,
    )
    .await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let stdout = text(&out.stdout);
    assert!(stdout.contains("[1/2]") && stdout.contains("content of https://a.example/"));
    assert!(stdout.contains("https://missing.example/: failed (target_not_found)"));

    let out = keenable(
        &home,
        port,
        &[
            "fetch",
            "https://missing.example/1",
            "https://missing.example/2",
        ],
        None,
    )
    .await;
    assert_eq!(out.status.code(), Some(6));
    assert!(text(&out.stderr).contains("all 2 URLs failed"));
}

#[tokio::test]
async fn keyless_batch_goes_through_the_daemon_to_the_public_endpoint() {
    let (port, stub) = spawn_stub().await;
    let home = temp_home("keylessbatch");
    let out = keenable(
        &home,
        port,
        &["search", "--batch", "a", "b", "c", "d", "e", "f"],
        None,
    )
    .await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(lines(&out).len(), 6);
    let seen = stub.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 6);
    assert!(
        seen.iter()
            .all(|s| s.path == "/v1/search/public" && !s.keyed)
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_closed_reader_stops_the_batch_from_sending_more_searches() {
    let (port, stub) = spawn_stub().await;
    let home = temp_home("closed");
    let queries: Vec<String> = (0..40).map(|i| format!("slow {i}")).collect();
    // A real `| head -1`, as users run it: the shell's pipe closes when head
    // exits, which is what the CLI must notice.
    let script = format!(
        "\"$KN\" search --batch {} {} {} | head -1",
        queries
            .iter()
            .map(|q| format!("'{q}'"))
            .collect::<Vec<_>>()
            .join(" "),
        KEY[0],
        KEY[1]
    );
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(60),
        tokio::process::Command::new("sh")
            .args(["-c", &script])
            .env("KN", env!("CARGO_BIN_EXE_keenable"))
            .env("KEENABLE_HOME", &home)
            .env("KEENABLE_API_URL", format!("http://127.0.0.1:{port}"))
            .env("KEENABLE_APP_TITLE", "keenable-cli-test")
            .env("NO_PROXY", "127.0.0.1,localhost")
            .env("no_proxy", "127.0.0.1,localhost")
            .env_remove("KEENABLE_API_KEY")
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output(),
    )
    .await
    .expect("keenable timed out")
    .unwrap();
    let first = text(&out.stdout);
    assert!(first.starts_with("{\"query\":\"slow 0\""), "{first}");
    // head exits as soon as it has the first line; the CLI notices on its
    // next write. Give it time to stop (or, if broken, to send them all).
    tokio::time::sleep(std::time::Duration::from_secs(4)).await;
    // 40 queries of 300ms each, 4 at a time: the run stops a few searches
    // after the reader left instead of sending all 40.
    let sent = stub.seen.lock().unwrap().len();
    assert!(sent < 20, "searches sent after the reader left: {sent}");
}
