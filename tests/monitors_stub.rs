//! `keenable monitors` end to end: the built binary against a loopback stub
//! of the Monitors API. Checks what each command sends (method, path, query,
//! body, headers) and how it prints the answer, in YAML and with `-p`. No
//! request leaves the machine.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

/// One request the stub received.
#[derive(Clone, Debug)]
struct Seen {
    method: String,
    /// Path with the query string, as sent.
    target: String,
    headers: HashMap<String, String>,
    body: Option<Value>,
}

/// Canned answers by `"METHOD /path"` (query left out): status and JSON body.
type Routes = HashMap<&'static str, (u16, Value)>;

struct Stub {
    base: String,
    log: Arc<Mutex<Vec<Seen>>>,
}

impl Stub {
    async fn start(routes: Routes) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let log = Arc::new(Mutex::new(Vec::new()));
        let (seen, routes) = (log.clone(), Arc::new(routes));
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

    fn seen(&self) -> Vec<Seen> {
        self.log.lock().unwrap().clone()
    }
}

async fn serve(
    stream: TcpStream,
    seen: Arc<Mutex<Vec<Seen>>>,
    routes: Arc<Routes>,
) -> std::io::Result<()> {
    let mut stream = BufReader::new(stream);
    let mut line = String::new();
    stream.read_line(&mut line).await?;
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let target = parts.next().unwrap_or_default().to_string();
    let mut headers = HashMap::new();
    loop {
        line.clear();
        if stream.read_line(&mut line).await? == 0 || line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            // Raw value: only the separator space and the line end go, so a
            // test sees padding the CLI failed to trim.
            let value = value.strip_prefix(' ').unwrap_or(value);
            let value = value.strip_suffix("\r\n").unwrap_or(value);
            headers.insert(name.trim().to_ascii_lowercase(), value.to_string());
        }
    }
    let len = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut raw = vec![0; len];
    stream.read_exact(&mut raw).await?;
    let body = serde_json::from_slice(&raw).ok();

    let path = target.split('?').next().unwrap_or_default();
    let (status, payload) = routes
        .iter()
        .find(|(route, _)| **route == format!("{method} {path}"))
        .map(|(_, answer)| answer.clone())
        .unwrap_or((
            404,
            json!({"error": "Not found", "type": "invalid_request_error", "code": "not_found"}),
        ));
    seen.lock().unwrap().push(Seen {
        method,
        target,
        headers,
        body,
    });
    let payload = payload.to_string();
    let response = format!(
        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{payload}",
        payload.len()
    );
    stream.get_mut().write_all(response.as_bytes()).await?;
    stream.get_mut().shutdown().await
}

/// A fresh `KEENABLE_HOME`, removed when dropped.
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
            "kn-monitors-{name}-{}-{nanos}-{n}",
            std::process::id()
        ));
        std::fs::create_dir(&dir).unwrap();
        // A fresh update-check cache, so -p never asks GitHub for a release.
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
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn keenable(home: &Path, api_url: &str, args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_keenable"));
    cmd.args(args)
        .env("KEENABLE_HOME", home)
        .env("KEENABLE_API_URL", api_url)
        .env("KEENABLE_APP_TITLE", "keenable-cli-test")
        .env("NO_COLOR", "1")
        // The stub is on loopback: bypass any proxy, including the macOS and
        // Windows system proxy the system-proxy feature reads.
        .env("NO_PROXY", "127.0.0.1,localhost")
        .env("no_proxy", "127.0.0.1,localhost")
        .stdin(std::process::Stdio::null())
        // A hung command must not outlive the test that timed out on it.
        .kill_on_drop(true);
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
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        // Forces colour even with NO_COLOR set.
        "CLICOLOR_FORCE",
    ] {
        cmd.env_remove(var);
    }
    cmd.envs(envs.iter().copied());
    tokio::time::timeout(std::time::Duration::from_secs(60), cmd.output())
        .await
        .expect("keenable timed out")
        .unwrap()
}

/// Runs `keenable monitors <args> --api-key keen_test` against the stub.
async fn monitors(stub: &Stub, args: &[&str]) -> (Output, String, String) {
    monitors_with_env(stub, args, &[]).await
}

/// `monitors` with extra environment variables set.
async fn monitors_with_env(
    stub: &Stub,
    args: &[&str],
    envs: &[(&str, &str)],
) -> (Output, String, String) {
    let home = Home::new("run");
    let mut all = vec!["monitors-v1"];
    all.extend_from_slice(args);
    all.extend_from_slice(&["--api-key", "keen_test"]);
    let out = keenable(&home.0, &stub.base, &all, envs).await;
    let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));
    (out, stdout, stderr)
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn monitor() -> Value {
    json!({
        "id": "mon_1",
        "name": "LLM releases",
        "status": "active",
        "search": {
            "query": "new open-weights LLM releases",
            "max_results": 5,
            "content": {"text": true},
            "include_domains": ["huggingface.co", "arxiv.org"]
        },
        "schedule": {"type": "cron", "value": "0 9 * * 1-5", "timezone": "Europe/Paris"},
        "next_run_at": "2026-12-01T08:00:00Z",
        "webhook": {
            "url": "https://example.com/hook",
            "events": ["monitor.result.found"],
            "secret": "whsec_123"
        },
        "metadata": {"team": "research"}
    })
}

fn result(title: &str) -> Value {
    json!({
        "title": title,
        "url": "https://example.com/a",
        "summary": "A model came out.",
        "importance": 4,
        "published_at": "2026-11-27",
        "same_story": 2
    })
}

#[tokio::test]
async fn create_sends_the_body_key_and_idempotency_key() {
    let stub = Stub::start(Routes::from([("POST /v1/monitors", (201, monitor()))])).await;
    let (out, stdout, stderr) = monitors(
        &stub,
        &[
            "create",
            "new open-weights LLM releases",
            "--every",
            "1d",
            "--metadata",
            "team=research",
            "--idempotency-key",
            " run-42 ",
        ],
    )
    .await;
    assert!(out.status.success(), "{stderr}");
    assert!(stdout.contains("id: mon_1"), "{stdout}");

    let seen = stub.seen();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(seen[0].method, "POST");
    assert_eq!(seen[0].target, "/v1/monitors");
    assert_eq!(seen[0].headers["x-api-key"], "keen_test");
    assert_eq!(seen[0].headers["idempotency-key"], "run-42");
    assert_eq!(
        seen[0].body,
        Some(json!({
            "search": {"query": "new open-weights LLM releases"},
            "schedule": {"type": "interval", "value": "1d"},
            "metadata": {"team": "research"}
        }))
    );
}

#[tokio::test]
async fn create_pretty_shows_the_monitor_and_the_one_time_secret() {
    let stub = Stub::start(Routes::from([("POST /v1/monitors", (201, monitor()))])).await;
    let (out, stdout, stderr) = monitors(&stub, &["create", "q", "-p"]).await;
    assert!(out.status.success(), "{stderr}");
    for line in [
        "LLM releases",
        "Query: new open-weights LLM releases",
        "Schedule: cron 0 9 * * 1-5 (Europe/Paris)",
        "Next run: 2026-12-01T08:00:00Z",
        "Options: max 5 results a run, with page text",
        "Only sites: huggingface.co, arxiv.org",
        "Webhook: https://example.com/hook",
        "Events: monitor.result.found",
        "Metadata: team=research",
    ] {
        assert!(stdout.contains(line), "missing {line:?} in:\n{stdout}");
    }
    // The one-time secret goes to stderr only, so `-p > file` never keeps it.
    assert!(stderr.contains("Webhook secret: whsec_123"), "{stderr}");
    assert!(!stdout.contains("whsec_123"), "{stdout}");
}

#[tokio::test]
async fn create_with_jq_or_fields_honors_them_and_shows_the_secret_on_stderr() {
    let stub = Stub::start(Routes::from([("POST /v1/monitors", (201, monitor()))])).await;
    let (out, stdout, stderr) = monitors(&stub, &["create", "q", "--jq", ".id"]).await;
    assert!(out.status.success(), "{stderr}");
    assert_eq!(stdout, "mon_1\n");
    assert!(stderr.contains("webhook secret: whsec_123"), "{stderr}");
    let (out, stdout, stderr) = monitors(&stub, &["create", "q", "--fields", "id"]).await;
    assert!(out.status.success(), "{stderr}");
    assert_eq!(stdout, "{\"id\":\"mon_1\"}\n");
    assert!(stderr.contains("webhook secret: whsec_123"), "{stderr}");
    // Plain JSON and YAML print the secret on stdout as sent, nothing more.
    let (_, stdout, stderr) = monitors(&stub, &["create", "q", "--json"]).await;
    assert!(stdout.contains("whsec_123"), "{stdout}");
    assert!(!stderr.contains("whsec_123"), "{stderr}");
}

#[tokio::test]
async fn list_pretty_pages_and_explains_an_empty_list() {
    let page = json!({"data": [monitor()], "has_more": true, "next_cursor": "cur_2"});
    let stub = Stub::start(Routes::from([("GET /v1/monitors", (200, page))])).await;
    let (out, stdout, stderr) =
        monitors(&stub, &["list", "--status", "active", "--limit", "1", "-p"]).await;
    assert!(out.status.success(), "{stderr}");
    assert!(stdout.contains("LLM releases"), "{stdout}");
    assert!(stderr.contains("More: add --cursor cur_2"), "{stderr}");
    assert_eq!(stub.seen()[0].target, "/v1/monitors?status=active&limit=1");

    let empty = json!({"data": [], "has_more": false});
    let stub = Stub::start(Routes::from([("GET /v1/monitors", (200, empty))])).await;
    let (_, _, stderr) = monitors(&stub, &["list", "-p"]).await;
    assert!(stderr.contains("No monitors yet"), "{stderr}");
    assert!(!stderr.contains("More:"), "{stderr}");
}

#[tokio::test]
async fn results_pretty_shows_facts_and_an_empty_hint() {
    let page = json!({"data": [result("Model X released")], "has_more": false});
    let stub = Stub::start(Routes::from([(
        "GET /v1/monitors/mon_1/results",
        (200, page),
    )]))
    .await;
    let (out, stdout, stderr) =
        monitors(&stub, &["results", "mon_1", "--min-importance", "4", "-p"]).await;
    assert!(out.status.success(), "{stderr}");
    for line in [
        "Model X released",
        "https://example.com/a",
        "A model came out.",
        // one_line collapses the two-space separators.
        "importance 4/5 published 2026-11-27 2 more on the same story",
    ] {
        assert!(stdout.contains(line), "missing {line:?} in:\n{stdout}");
    }
    assert_eq!(
        stub.seen()[0].target,
        "/v1/monitors/mon_1/results?min_importance=4"
    );

    let empty = json!({"data": []});
    let stub = Stub::start(Routes::from([(
        "GET /v1/monitors/mon_1/results",
        (200, empty),
    )]))
    .await;
    let (_, _, stderr) = monitors(&stub, &["results", "mon_1", "-p"]).await;
    assert!(stderr.contains("No results yet"), "{stderr}");
}

#[tokio::test]
async fn runs_run_and_trigger_pretty() {
    let failed = json!({
        "id": "run_2",
        "status": "failed",
        "created_at": "2026-11-28T09:00:00Z",
        "error": {"message": "search timed out"}
    });
    let done = json!({
        "id": "run_1",
        "status": "succeeded",
        "created_at": "2026-11-27T09:00:00Z",
        "results": [result("Model Y")]
    });
    let stub = Stub::start(Routes::from([
        (
            "GET /v1/monitors/mon_1/runs",
            (200, json!({"data": [failed], "has_more": false})),
        ),
        ("GET /v1/monitors/mon_1/runs/run_1", (200, done.clone())),
        ("POST /v1/monitors/mon_1/trigger", (202, done)),
    ]))
    .await;

    let (_, stdout, _) = monitors(&stub, &["runs", "mon_1", "-p"]).await;
    assert!(stdout.contains("run_2  failed"), "{stdout}");
    assert!(stdout.contains("search timed out"), "{stdout}");

    let (_, stdout, _) = monitors(&stub, &["run", "mon_1", "run_1", "-p"]).await;
    assert!(stdout.contains("run_1  succeeded"), "{stdout}");
    assert!(stdout.contains("1 results"), "{stdout}");
    assert!(stdout.contains("Model Y"), "{stdout}");

    let (out, _, stderr) = monitors(&stub, &["trigger", "mon_1"]).await;
    assert!(out.status.success(), "{stderr}");
    let trigger = &stub.seen()[2];
    assert_eq!(trigger.method, "POST");
    assert_eq!(trigger.body, Some(json!({})));
}

#[tokio::test]
async fn deliveries_and_stats_pretty() {
    let deliveries = json!({"data": [
        {"type": "monitor.result.found", "delivered_at": "2026-11-28T09:00:01Z",
         "created_at": "2026-11-28T09:00:00Z", "attempts": 1},
        {"type": "monitor.run.failed", "delivered_at": null,
         "created_at": "2026-11-28T10:00:00Z", "attempts": 3, "last_error": "HTTP 500"}
    ]});
    let stub = Stub::start(Routes::from([
        ("GET /v1/monitors/mon_1/deliveries", (200, deliveries)),
        (
            "GET /v1/monitors/stats",
            (200, json!({"active": 2, "paused": 1})),
        ),
    ]))
    .await;

    let (_, stdout, _) = monitors(&stub, &["deliveries", "mon_1", "-p"]).await;
    assert!(
        stdout.contains("monitor.result.found  delivered"),
        "{stdout}"
    );
    assert!(stdout.contains("monitor.run.failed  pending"), "{stdout}");
    assert!(stdout.contains("attempts 3"), "{stdout}");
    assert!(stdout.contains("HTTP 500"), "{stdout}");

    let (_, stdout, _) = monitors(&stub, &["stats", "-p"]).await;
    assert!(stdout.contains("active: 2"), "{stdout}");
    assert!(stdout.contains("paused: 1"), "{stdout}");
}

#[tokio::test]
async fn pause_resume_update_and_get_send_one_path_segment() {
    let stub = Stub::start(Routes::from([
        ("PATCH /v1/monitors/mon%2F1", (200, monitor())),
        ("GET /v1/monitors/mon%2F1", (200, monitor())),
    ]))
    .await;
    for (args, method, body) in [
        (
            vec!["pause", "mon/1"],
            "PATCH",
            Some(json!({"status": "paused"})),
        ),
        (
            vec!["resume", "mon/1"],
            "PATCH",
            Some(json!({"status": "active"})),
        ),
        (
            vec!["update", "mon/1", "--no-schedule", "--no-webhook"],
            "PATCH",
            Some(json!({"schedule": null, "webhook": null})),
        ),
        (vec!["get", "mon/1"], "GET", None),
    ] {
        let (out, _, stderr) = monitors(&stub, &args).await;
        assert!(out.status.success(), "{args:?}: {stderr}");
        let last = stub.seen().pop().unwrap();
        assert_eq!(last.method, method, "{args:?}");
        assert_eq!(last.target, "/v1/monitors/mon%2F1", "{args:?}");
        assert_eq!(last.body, body, "{args:?}");
    }
}

#[tokio::test]
async fn delete_without_a_terminal_refuses_and_deletes_nothing() {
    let stub = Stub::start(Routes::from([
        (
            "GET /v1/monitors/mon_1",
            (200, json!({"id": "mon_1", "name": "EU AI Act enforcement"})),
        ),
        (
            "DELETE /v1/monitors/mon_1",
            (200, json!({"id": "mon_1", "deleted": true})),
        ),
    ]))
    .await;
    let (out, stdout, stderr) = monitors(&stub, &["delete", "mon_1"]).await;
    assert_eq!(out.status.code(), Some(1));
    assert!(stdout.contains("Confirmation required"), "{stdout}");
    assert!(stdout.contains("code: confirmation_required"), "{stdout}");
    // The refusal names the monitor (from a read-only GET), and sends an
    // agent back to the user instead of straight to --yes.
    assert!(
        stdout.contains("\"EU AI Act enforcement\" (mon_1)"),
        "{stdout}"
    );
    assert!(
        stdout.contains("Confirm with the user, then rerun with --yes"),
        "{stdout}"
    );
    assert!(!stdout.contains("KEENABLE_YES"), "{stdout}");
    assert!(stderr.contains("error: Confirmation required"), "{stderr}");
    let seen = stub.seen();
    assert!(seen.iter().all(|r| r.method == "GET"), "{seen:?}");

    let (out, _, stderr) = monitors(&stub, &["delete", "mon_1", "--yes"]).await;
    assert!(out.status.success(), "{stderr}");
    let seen = stub.seen();
    let last = seen.last().unwrap();
    assert_eq!(last.method, "DELETE");
    // --yes asks nothing, so it reads nothing first.
    assert_eq!(
        seen.iter().filter(|r| r.method == "GET").count(),
        1,
        "{seen:?}"
    );
}

#[tokio::test]
async fn delete_refusal_names_the_id_when_the_monitor_cannot_be_read() {
    let stub = Stub::start(Routes::new()).await;
    let (out, stdout, _) = monitors(&stub, &["delete", "mon_9", "--json"]).await;
    assert_eq!(out.status.code(), Some(1));
    let v: serde_json::Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(v["code"], "confirmation_required");
    assert!(
        v["message"]
            .as_str()
            .unwrap()
            .starts_with("Deleting mon_9 removes"),
        "{v}"
    );
    assert!(stub.seen().iter().all(|r| r.method == "GET"));
}

#[tokio::test]
async fn keenable_yes_does_not_approve_a_delete() {
    let stub = Stub::start(Routes::from([(
        "DELETE /v1/monitors/mon_1",
        (200, json!({"id": "mon_1", "deleted": true})),
    )]))
    .await;
    for value in ["1", "yes", "0", "", "maybe"] {
        let (out, stdout, stderr) =
            monitors_with_env(&stub, &["delete", "mon_1"], &[("KEENABLE_YES", value)]).await;
        assert_eq!(out.status.code(), Some(1), "{value:?}: {stderr}");
        assert!(stdout.contains("Confirmation required"), "{stdout}");
        // The variable is never read here, so it never warns either.
        assert!(!stderr.contains("KEENABLE_YES"), "{value:?}: {stderr}");
    }
    assert!(
        stub.seen().iter().all(|r| r.method != "DELETE"),
        "{:?}",
        stub.seen()
    );
}

#[tokio::test]
async fn without_a_key_nothing_is_sent() {
    let stub = Stub::start(Routes::new()).await;
    let home = Home::new("no-key");
    let out = keenable(&home.0, &stub.base, &["monitors-v1", "list"], &[]).await;
    assert_eq!(out.status.code(), Some(3));
    let stdout = text(&out.stdout);
    assert!(stdout.contains("authentication_error"), "{stdout}");
    assert!(stdout.contains("keenable login"), "{stdout}");
    assert!(stub.seen().is_empty());
}

#[tokio::test]
async fn api_errors_exit_with_their_code_and_print_yaml() {
    let stub = Stub::start(Routes::new()).await;
    let (out, stdout, stderr) = monitors(&stub, &["get", "mon_missing"]).await;
    assert_eq!(out.status.code(), Some(8), "{stderr}");
    assert!(stdout.contains("code: not_found"), "{stdout}");
    assert!(stderr.starts_with("error: "), "{stderr}");
}

#[tokio::test]
async fn pretty_output_drops_terminal_control_characters() {
    let mut m = monitor();
    m["name"] = json!("evil\u{1b}]0;pwned\u{7}name");
    let stub = Stub::start(Routes::from([("GET /v1/monitors/mon_1", (200, m))])).await;
    let (out, stdout, stderr) = monitors(&stub, &["get", "mon_1", "-p"]).await;
    assert!(out.status.success(), "{stderr}");
    // one_line turns each control character into a space.
    assert!(stdout.contains("evil ]0;pwned name"), "{stdout:?}");
    for stream in [&stdout, &stderr] {
        assert!(!stream.contains('\u{1b}'), "{stream:?}");
        assert!(!stream.contains('\u{7}'), "{stream:?}");
    }
}

async fn live(stub: &Stub, home: &Home, args: &[&str]) -> Output {
    let mut all = vec!["monitors"];
    all.extend_from_slice(args);
    all.extend_from_slice(&["--api-key", "keen_test", "--json"]);
    keenable(&home.0, &stub.base, &all, &[]).await
}

#[tokio::test]
async fn live_monitor_flags_map_to_the_v2_body() {
    let stub = Stub::start(Routes::from([
        (
            "POST /v2/monitors",
            (201, json!({"id":"m","search":{"query":"banks"}})),
        ),
        (
            "GET /v2/monitors/m/deliveries/dlv_42",
            (200, json!({"results":[], "next_cursor":null})),
        ),
        ("PATCH /v2/monitors/m", (200, json!({"id":"m"}))),
        (
            "GET /v2/monitors/m/deliveries",
            (200, json!({"data":[],"has_more":false})),
        ),
    ]))
    .await;
    let home = Home::new("live");
    for args in [
        &[
            "create",
            "--query",
            "banks",
            "--objective",
            "only rounds over $10M",
            "--exclude-domain",
            "a.com,b.com",
            "--moderation",
            "strict",
            "--cron",
            "0 9 * * *",
            "--timezone",
            "UTC",
            "--max-results",
            "5",
            "--min-importance",
            "notable",
            "--metadata",
            "team=research",
            "--webhook",
            "https://example.com/hook",
            "--event",
            "monitor.delivered,monitor.paused",
            "--webhook-header",
            "Authorization: Bearer x",
        ][..],
        &["create", "banks", "--interval", "90m"][..],
        &["update", "m", "--max-results", "unlimited", "--no-schedule"][..],
        &["update", "m", "--query", "banks", "--objective", "deals"][..],
        &["deliveries", "m", "--after", "dlv_13", "--limit", "5"][..],
        &["update", "m", "--deduplicate", "false"][..],
        &["delivery-page", "m", "dlv_42", "--cursor", "dlv_42.50"][..],
        &["update", "m", "--objective", "deals"][..],
        &["create", "banks", "--live"][..],
        &["update", "m", "--live", "--snippet-max-length", "300"][..],
        &["update", "m", "--snippet-max-length", "default"][..],
        &["create", "banks", "--snippet-max-length", "10000"][..],
    ] {
        let out = live(&stub, &home, args).await;
        assert!(out.status.success(), "{args:?}: {}", text(&out.stderr));
    }
    let seen = stub.seen();
    assert_eq!(
        seen[0].body,
        Some(json!({
            "search": {"query": "banks", "objective": "only rounds over $10M",
                       "exclude_domains": ["a.com", "b.com"], "moderation": "strict"},
            "max_results": 5,
            "min_importance": "notable",
            "metadata": {"team": "research"},
            "schedule": {"cron": "0 9 * * *", "timezone": "UTC"},
            "webhook": {"url": "https://example.com/hook",
                        "events": ["monitor.delivered", "monitor.paused"],
                        "headers": {"Authorization": "Bearer x"}},
        }))
    );
    assert_eq!(
        seen[1].body,
        Some(json!({"search": {"query": "banks"}, "schedule": {"interval": "90m"}}))
    );
    assert_eq!(
        seen[2].body,
        Some(json!({"max_results": null, "schedule": "live"}))
    );
    assert_eq!(
        seen[3].body,
        Some(json!({"search": {"query": "banks", "objective": "deals"}}))
    );
    assert_eq!(
        seen[7].body,
        Some(json!({"search": {"objective": "deals"}}))
    );
    assert_eq!(
        seen[8].body,
        Some(json!({"search": {"query": "banks"}, "schedule": "live"}))
    );
    assert_eq!(
        seen[9].body,
        Some(json!({"schedule": "live", "snippet_max_length": 300}))
    );
    assert_eq!(seen[10].body, Some(json!({"snippet_max_length": null})));
    assert_eq!(
        seen[11].body,
        Some(json!({"search": {"query": "banks"}, "snippet_max_length": 10000}))
    );
    assert_eq!(seen[5].body, Some(json!({"deduplicate": false})));
    assert_eq!(
        seen[6].target,
        "/v2/monitors/m/deliveries/dlv_42?cursor=dlv_42.50"
    );
    assert_eq!(
        seen[4].target,
        "/v2/monitors/m/deliveries?after=dlv_13&limit=5"
    );
}

#[tokio::test]
async fn live_monitor_flags_the_api_would_refuse_are_usage_errors() {
    let stub = Stub::start(Routes::new()).await;
    let home = Home::new("live-usage");
    for args in [
        &["update", "m"][..],
        &["create", "banks", "--timezone", "UTC"][..],
        &["create", "banks", "--interval", "1h", "--cron", "0 9 * * *"][..],
        &["create", "banks", "--event", "monitor.delivered"][..],
        &["create", "banks", "--max-results", "0"][..],
        &["create", "banks", "--min-importance", "all"][..],
        &["create", "banks", "--max-matches", "5"][..],
        &["create", "banks", "--every", "1d"][..],
        &["create", "banks", "--schedule", "live"][..],
        &["create", "banks", "--live", "--interval", "1h"][..],
        &["update", "m", "--live", "--no-schedule"][..],
        &["create", "banks", "--snippet-max-length", "179"][..],
        &["create", "banks", "--snippet-max-length", "10001"][..],
        &["list", "--status", "invalid"][..],
    ] {
        let out = live(&stub, &home, args).await;
        assert_eq!(out.status.code(), Some(2), "{args:?}");
    }
    assert!(stub.seen().is_empty());
}

#[tokio::test]
async fn live_trigger_and_restore_send_zero_content_length() {
    let stub = Stub::start(Routes::from([
        ("POST /v2/monitors/m/trigger", (202, json!({"id":"m"}))),
        ("POST /v2/monitors/m/restore", (200, json!({"id":"m"}))),
    ]))
    .await;
    let home = Home::new("empty-post");
    for action in ["trigger", "restore"] {
        let out = live(&stub, &home, &[action, "m"]).await;
        assert!(out.status.success(), "{}", text(&out.stderr));
    }
    let seen = stub.seen();
    assert_eq!(seen.len(), 2);
    for call in &seen {
        assert_eq!(
            call.headers.get("content-length").map(String::as_str),
            Some("0")
        );
        assert!(call.body.is_none());
    }
}

#[tokio::test]
async fn live_deleted_filter_and_credential_binding() {
    let stub = Stub::start(Routes::from([
        (
            "GET /v2/monitors",
            (200, json!({"data":[],"has_more":false})),
        ),
        ("POST /v2/monitors", (201, json!({"id":"m"}))),
    ]))
    .await;
    let home = Home::new("binding");
    assert!(
        live(&stub, &home, &["list", "--status", "deleted"])
            .await
            .status
            .success()
    );
    let args = [
        "monitors",
        "create",
        "topic",
        "--webhook",
        "https://example.com/hook",
        "--webhook-header-env",
        "Authorization=HOOK_TEST",
        "--api-key",
        "test",
        "--json",
    ];
    let out = keenable(
        &home.0,
        &stub.base,
        &args,
        &[("HOOK_TEST", "Bearer sample")],
    )
    .await;
    assert!(out.status.success());
    assert_eq!(stub.seen()[0].target, "/v2/monitors?status=deleted");
    assert_eq!(
        stub.seen()[1].body.as_ref().unwrap()["webhook"]["headers"]["Authorization"],
        "Bearer sample"
    );
    let out = live(
        &stub,
        &home,
        &[
            "create",
            "topic",
            "--webhook",
            "https://example.com/hook",
            "--webhook-header",
            "private-value",
        ],
    )
    .await;
    assert_eq!(out.status.code(), Some(2));
    assert!(!String::from_utf8_lossy(&out.stderr).contains("private-value"));
}

#[tokio::test]
async fn live_no_schedule_is_a_deprecated_live() {
    let stub = Stub::start(Routes::from([(
        "PATCH /v2/monitors/m",
        (200, json!({"id":"m","schedule":"live"})),
    )]))
    .await;
    let home = Home::new("no-schedule");
    let out = live(&stub, &home, &["update", "m", "--no-schedule"]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains("--no-schedule is deprecated; use --live"),
        "{}",
        text(&out.stderr)
    );
    assert_eq!(stub.seen()[0].body, Some(json!({"schedule": "live"})));
}

#[tokio::test]
async fn live_delete_shows_when_it_can_be_restored() {
    let deleted = json!({
        "id": "m",
        "status": "deleted",
        "deleted_at": "2026-12-09T10:00:00Z",
        "next_delivery_at": null,
        "restorable_until": "2027-01-08T10:00:00Z",
    });
    let stub = Stub::start(Routes::from([
        ("DELETE /v2/monitors/m", (200, deleted.clone())),
        (
            "GET /v2/monitors",
            (200, json!({"data": [deleted], "has_more": false})),
        ),
    ]))
    .await;
    let home = Home::new("deleted-view");
    for args in [
        &[
            "monitors",
            "delete",
            "m",
            "--yes",
            "--api-key",
            "keen_test",
            "-p",
        ][..],
        &[
            "monitors",
            "list",
            "--status",
            "deleted",
            "--api-key",
            "keen_test",
            "-p",
        ][..],
    ] {
        let out = keenable(&home.0, &stub.base, args, &[]).await;
        assert!(out.status.success(), "{}", text(&out.stderr));
        let stdout = text(&out.stdout);
        for expected in [
            "status: deleted",
            "deleted_at: 2026-12-09T10:00:00Z",
            "restorable_until: 2027-01-08T10:00:00Z",
        ] {
            assert!(stdout.contains(expected), "{args:?}: {stdout}");
        }
    }
}
