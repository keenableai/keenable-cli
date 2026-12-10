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
    let mut all = vec!["monitors"];
    all.extend_from_slice(args);
    all.extend_from_slice(&["--api-key", "keen_test"]);
    let out = keenable(&home.0, &stub.base, &all, envs).await;
    let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));
    (out, stdout, stderr)
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[tokio::test]
async fn delete_without_a_terminal_refuses_and_deletes_nothing() {
    let stub = Stub::start(Routes::from([
        (
            "GET /v2/monitors/mon_1",
            (200, json!({"id": "mon_1", "name": "EU AI Act enforcement"})),
        ),
        (
            "DELETE /v2/monitors/mon_1",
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
        stdout.contains("It can be restored for 30 days"),
        "{stdout}"
    );
    assert!(
        stdout.contains("Confirm with the user before passing --yes"),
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
        v["message"].as_str().unwrap().starts_with("Delete mon_9?"),
        "{v}"
    );
    assert!(stub.seen().iter().all(|r| r.method == "GET"));
}

#[tokio::test]
async fn keenable_yes_does_not_approve_a_delete() {
    let stub = Stub::start(Routes::from([(
        "DELETE /v2/monitors/mon_1",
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
    let out = keenable(&home.0, &stub.base, &["monitors", "list"], &[]).await;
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

/// A v2 monitor whose answer carries the one-time webhook secret.
fn monitor_with_secret() -> Value {
    json!({
        "id": "mon_1",
        "name": "LLM releases",
        "status": "active",
        "search": {"query": "new open-weights LLM releases"},
        "webhook": {"url": "https://example.com/hook", "secret": "whsec_123"}
    })
}

#[tokio::test]
async fn create_with_jq_or_fields_honors_them_and_shows_the_secret_on_stderr() {
    let stub = Stub::start(Routes::from([(
        "POST /v2/monitors",
        (201, monitor_with_secret()),
    )]))
    .await;
    let (out, stdout, stderr) = monitors(&stub, &["create", "q", "--jq", ".id"]).await;
    assert!(out.status.success(), "{stderr}");
    assert_eq!(stdout, "mon_1\n");
    assert!(stderr.contains("webhook secret: whsec_123"), "{stderr}");
    let (out, stdout, stderr) = monitors(&stub, &["create", "q", "--fields", "id"]).await;
    assert!(out.status.success(), "{stderr}");
    assert_eq!(stdout, "{\"id\":\"mon_1\"}\n");
    assert!(stderr.contains("webhook secret: whsec_123"), "{stderr}");
    // -p prints it on stderr too, so a discarded stdout never loses it.
    let (out, _, stderr) = monitors(&stub, &["create", "q", "-p"]).await;
    assert!(out.status.success(), "{stderr}");
    assert!(stderr.contains("Webhook secret: whsec_123"), "{stderr}");
    // Plain JSON and YAML print the secret on stdout as sent, nothing more.
    let (_, stdout, stderr) = monitors(&stub, &["create", "q", "--json"]).await;
    assert!(stdout.contains("whsec_123"), "{stdout}");
    assert!(!stderr.contains("whsec_123"), "{stderr}");
}

#[tokio::test]
async fn pretty_output_drops_terminal_control_characters() {
    let mut m = monitor_with_secret();
    m["name"] = json!("evil\u{1b}]0;pwned\u{7}name");
    let stub = Stub::start(Routes::from([("GET /v2/monitors/mon_1", (200, m))])).await;
    let (out, stdout, stderr) = monitors(&stub, &["get", "mon_1", "-p"]).await;
    assert!(out.status.success(), "{stderr}");
    assert!(stdout.contains("pwned"), "{stdout:?}");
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

/// The API's 404 for a monitor that isn't there, with the catalog's generic fix.
fn no_monitor(id: &str) -> (u16, Value) {
    (
        404,
        json!({
            "error": "Not found",
            "type": "invalid_request_error",
            "code": "not_found",
            "message": format!("No monitor {id} in this organization; list yours with GET /v2/monitors."),
            "fix": "Nothing was found for this request: read \"message\", correct it and retry.",
        }),
    )
}

#[tokio::test]
async fn a_missing_monitor_hints_cli_commands_not_rest() {
    let stub = Stub::start(Routes::from([
        ("GET /v2/monitors/mon_gone", no_monitor("mon_gone")),
        ("PATCH /v2/monitors/mon_gone", no_monitor("mon_gone")),
        ("POST /v2/monitors/mon_gone/trigger", no_monitor("mon_gone")),
        ("DELETE /v2/monitors/mon_gone", no_monitor("mon_gone")),
        (
            "GET /v2/monitors/mon_gone/deliveries",
            no_monitor("mon_gone"),
        ),
    ]))
    .await;
    for args in [
        &["get", "mon_gone"][..],
        &["pause", "mon_gone"][..],
        &["resume", "mon_gone"][..],
        &["update", "mon_gone", "--live"][..],
        &["trigger", "mon_gone"][..],
        &["delete", "mon_gone", "--yes"][..],
        &["deliveries", "mon_gone"][..],
    ] {
        let mut json_args = args.to_vec();
        json_args.push("--json");
        let (out, stdout, stderr) = monitors(&stub, &json_args).await;
        assert_eq!(out.status.code(), Some(8), "{args:?}: {stderr}");
        let v: Value = serde_json::from_str(stdout.trim()).unwrap();
        assert_eq!(v["code"], "not_found", "{args:?}");
        let hint = v["hint"].as_str().unwrap();
        assert!(
            hint.contains("`keenable monitors list`"),
            "{args:?}: {hint}"
        );
        assert!(
            hint.contains("`keenable monitors restore mon_gone`"),
            "{args:?}: {hint}"
        );
        // `fix` carries the same hint, not the catalog's "correct it and retry".
        assert_eq!(v["fix"], v["hint"], "{args:?}: {v}");
        assert!(!stdout.contains("retry"), "{args:?}: {stdout}");

        let mut pretty = args.to_vec();
        pretty.push("-p");
        let (out, _, stderr) = monitors(&stub, &pretty).await;
        assert_eq!(out.status.code(), Some(8), "{args:?}: {stderr}");
        assert!(
            stderr.contains("keenable monitors list"),
            "{args:?}: {stderr}"
        );
        assert!(
            !stderr.contains("correct it and retry"),
            "{args:?}: {stderr}"
        );
    }
}

#[tokio::test]
async fn a_deleted_monitor_gets_the_restore_hint_in_fix_too() {
    let deleted = (
        404,
        json!({
            "error": "Not found",
            "type": "invalid_request_error",
            "code": "not_found",
            "message": "Monitor mon_del is deleted; restore it with POST /v2/monitors/mon_del/restore until 2027-01-09T11:33:49Z.",
            "fix": "Nothing was found for this request: read \"message\", correct it and retry.",
        }),
    );
    let stub = Stub::start(Routes::from([("GET /v2/monitors/mon_del", deleted)])).await;
    let (out, stdout, _) = monitors(&stub, &["get", "mon_del", "--json"]).await;
    assert_eq!(out.status.code(), Some(8));
    let v: Value = serde_json::from_str(stdout.trim()).unwrap();
    let fix = v["fix"].as_str().unwrap();
    assert!(fix.contains("keenable monitors restore mon_del"), "{v}");
    assert_eq!(v["fix"], v["hint"], "{v}");
}

#[tokio::test]
async fn restore_and_delivery_page_404s_have_their_own_hints() {
    let stub = Stub::start(Routes::new()).await;
    let (out, stdout, _) = monitors(&stub, &["restore", "mon_old"]).await;
    assert_eq!(out.status.code(), Some(8));
    // The stub's 404 has no fix, so none is added.
    assert!(!stdout.contains("fix:"), "{stdout}");
    assert!(
        stdout.contains("keenable monitors list --status deleted"),
        "{stdout}"
    );
    let (out, stdout, _) =
        monitors(&stub, &["delivery-page", "mon_1", "dlv_9", "--cursor", "c"]).await;
    assert_eq!(out.status.code(), Some(8));
    assert!(
        stdout.contains("keenable monitors deliveries mon_1"),
        "{stdout}"
    );
}

/// `keenable <args>` with the key in KEENABLE_API_KEY, as a user with a
/// key in the environment runs it.
async fn with_env_key(stub: &Stub, home: &Home, args: &[&str]) -> (Output, String) {
    let out = keenable(
        &home.0,
        &stub.base,
        args,
        &[("KEENABLE_API_KEY", "keen_test")],
    )
    .await;
    let stderr = text(&out.stderr);
    (out, stderr)
}

/// The command on the line under "More monitors:", split into arguments.
fn printed_command(stderr: &str) -> Vec<String> {
    let mut lines = stderr.lines();
    lines
        .find(|l| l.trim() == "More monitors:")
        .unwrap_or_else(|| panic!("{stderr}"));
    let command = lines.next().unwrap().trim();
    let args: Vec<String> = command.split(' ').map(String::from).collect();
    assert_eq!(args[0], "keenable", "{command}");
    args[1..].to_vec()
}

#[tokio::test]
async fn following_the_next_page_command_reads_page_three() {
    let page = json!({"data": [{"id": "mon_3"}], "has_more": true, "next_cursor": "-cur_3"});
    let stub = Stub::start(Routes::from([("GET /v2/monitors", (200, page))])).await;
    let home = Home::new("paging");
    // Page two, already with a cursor and a hyphen-leading name.
    let (out, stderr) = with_env_key(
        &stub,
        &home,
        &[
            "monitors",
            "list",
            "--status",
            "active",
            "--name=-draft",
            "--limit",
            "1",
            "--metadata",
            "team=research",
            "--cursor=cur_2",
            "-p",
        ],
    )
    .await;
    assert!(out.status.success(), "{stderr}");
    let next = printed_command(&stderr);
    assert_eq!(
        next.join(" "),
        "monitors list --status=active --name=-draft --limit=1 --metadata=team=research --cursor=-cur_3 -p"
    );
    let args: Vec<&str> = next.iter().map(String::as_str).collect();
    let (out, stderr) = with_env_key(&stub, &home, &args).await;
    assert!(out.status.success(), "{stderr}");
    let seen = stub.seen();
    let (first, last) = (&seen[0].target, &seen[seen.len() - 1].target);
    assert!(first.contains("cursor=cur_2"), "{first}");
    assert!(last.contains("cursor=-cur_3"), "{last}");
    for part in [
        "status=active",
        "name=-draft",
        "limit=1",
        "metadata%5Bteam%5D=research",
    ] {
        assert!(last.contains(part), "{part}: {last}");
    }
}

#[tokio::test]
async fn the_next_page_hint_falls_back_when_the_command_cant_be_printed() {
    let page = |cursor: Value| json!({"data": [], "has_more": true, "next_cursor": cursor});
    // A one-shot --api-key is never echoed: the cursor alone, to put in
    // place of any --cursor.
    let stub = Stub::start(Routes::from([(
        "GET /v2/monitors",
        (200, page("cur_3".into())),
    )]))
    .await;
    let (out, _, stderr) = monitors(&stub, &["list", "--cursor", "cur_2", "-p"]).await;
    assert!(out.status.success(), "{stderr}");
    assert!(stderr.contains("in place of any --cursor"), "{stderr}");
    assert!(
        stderr.lines().any(|l| l.trim() == "--cursor=cur_3"),
        "{stderr}"
    );
    assert!(!stderr.contains("keen_test"), "{stderr}");
    // A filter that would need quoting: the same, without the command.
    let home = Home::new("quoted");
    let (out, stderr) = with_env_key(
        &stub,
        &home,
        &["monitors", "list", "--name", "EU  AI", "-p"],
    )
    .await;
    assert!(out.status.success(), "{stderr}");
    assert!(
        stderr.lines().any(|l| l.trim() == "--cursor=cur_3"),
        "{stderr}"
    );
    // A cursor a shell would change: read it from the output.
    for odd in ["~/p2", "=x", "a b"] {
        let stub = Stub::start(Routes::from([(
            "GET /v2/monitors",
            (200, page(odd.into())),
        )]))
        .await;
        let (out, _, stderr) = monitors(&stub, &["list", "-p"]).await;
        assert!(out.status.success(), "{stderr}");
        assert!(
            stderr.contains("rerun with --cursor set to next_cursor above"),
            "{odd}: {stderr}"
        );
        assert!(!stderr.contains("--cursor="), "{odd}: {stderr}");
    }
    // has_more without a cursor: nothing to page with.
    for missing in [Value::Null, "".into()] {
        let stub = Stub::start(Routes::from([(
            "GET /v2/monitors",
            (200, page(missing.clone())),
        )]))
        .await;
        let (out, _, stderr) = monitors(&stub, &["list", "-p"]).await;
        assert!(out.status.success(), "{stderr}");
        assert!(
            stderr.contains("sent no next_cursor"),
            "{missing}: {stderr}"
        );
        assert!(!stderr.contains("--cursor"), "{missing}: {stderr}");
    }
    // JSON and YAML output stay as sent, with no extra line.
    let (out, stdout, stderr) = monitors(&stub, &["list", "--json"]).await;
    assert!(out.status.success(), "{stderr}");
    assert_eq!(
        serde_json::from_str::<Value>(stdout.trim()).unwrap(),
        page("cur_3".into())
    );
    assert!(!stderr.contains("More monitors"), "{stderr}");
    let (_, _, stderr) = monitors(&stub, &["list"]).await;
    assert!(!stderr.contains("More monitors"), "{stderr}");
}
