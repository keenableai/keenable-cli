//! `KEENABLE_API_URL` end to end, and `-` reading the search query or fetch
//! URLs from stdin: the built binary against a loopback stub API. No request
//! leaves the machine.

use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

/// One request the stub API received.
#[derive(Clone, Debug)]
struct Seen {
    method: String,
    path: String,
    api_key: Option<String>,
    body: Value,
}

type Log = Arc<Mutex<Vec<Seen>>>;

/// Serve canned JSON on a loopback port. Each result URL echoes the request
/// path, so output shows which endpoint answered.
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
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);

    // A fetch of `https://fail.example/` answers with one read page and that
    // URL as a failed page.
    let fails = body["urls"]
        .as_array()
        .is_some_and(|urls| urls.iter().any(|u| u == "https://fail.example/"));
    let payload = if fails {
        r#"{"results":[{"url":"https://example.org/","title":"stub"},{"url":"https://fail.example/","error":{"status":404,"error":"Target failed","type":"target_error","code":"target_http_error","message":"The site answered 404 for /private-detail"}}]}"#.to_string()
    } else {
        format!(r#"{{"results":[{{"url":"https://stub.example{path}","title":"stub"}}]}}"#)
    };
    // `/redirect/<port>/...` answers with a redirect to another loopback port.
    let redirect = path
        .strip_prefix("/redirect/")
        .and_then(|rest| rest.split_once('/'))
        .map(|(port, rest)| format!("http://127.0.0.1:{port}/{rest}"));
    seen.lock().unwrap().push(Seen {
        method,
        path,
        api_key,
        body,
    });
    if let Some(location) = redirect {
        let response = format!(
            "HTTP/1.1 307 Temporary Redirect\r\nlocation: {location}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
        );
        stream.get_mut().write_all(response.as_bytes()).await?;
        return stream.get_mut().shutdown().await;
    }
    let response = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
        payload.len(),
        payload
    );
    stream.get_mut().write_all(response.as_bytes()).await?;
    stream.get_mut().shutdown().await
}

/// A fresh `KEENABLE_HOME`. Under /tmp on Unix: the daemon socket path must
/// stay below the 104-byte macOS limit, which the default temp dir breaks.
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
    // A fresh, confirmed update-check cache, so -p runs and doctor never ask
    // GitHub for a release.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    std::fs::write(
        dir.join(".keenable/.update_check"),
        format!(r#"{{"last_check":{now},"latest_version":"0.0.0","fetched":true}}"#),
    )
    .unwrap();
    dir
}

/// The binary with a test home and base, and no key or proxy from the
/// environment.
fn command(home: &Path, api_url: &str, args: &[&str]) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_keenable"));
    cmd.args(args)
        .env("KEENABLE_HOME", home)
        .env("KEENABLE_API_URL", api_url)
        .env("KEENABLE_APP_TITLE", "keenable-cli-test")
        // Plain text, so lines compare as printed (no ANSI styling).
        .env("NO_COLOR", "1");
    for var in [
        "CLICOLOR_FORCE",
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
    ] {
        cmd.env_remove(var);
    }
    cmd
}

async fn keenable(home: &Path, api_url: &str, args: &[&str]) -> Output {
    let mut cmd = command(home, api_url, args);
    cmd.stdin(Stdio::null());
    tokio::time::timeout(std::time::Duration::from_secs(60), cmd.output())
        .await
        .expect("keenable timed out")
        .unwrap()
}

/// Run the binary with `input` piped to stdin.
async fn keenable_with_input(home: &Path, api_url: &str, args: &[&str], input: &str) -> Output {
    run_with_input(command(home, api_url, args), input).await
}

async fn run_with_input(mut cmd: tokio::process::Command, input: &str) -> Output {
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    // The CLI may exit before reading stdin (a usage error): ignore EPIPE.
    let _ = stdin.write_all(input.as_bytes()).await;
    drop(stdin);
    tokio::time::timeout(std::time::Duration::from_secs(60), child.wait_with_output())
        .await
        .expect("keenable timed out")
        .unwrap()
}

/// The test key. Commands take it from `KEENABLE_API_KEY`: `--api-key <KEY>`
/// is refused (other users of the machine can read arguments).
const TEST_KEY: &str = "keen_test";

/// Run the binary with `TEST_KEY` in `KEENABLE_API_KEY`.
async fn keenable_keyed(home: &Path, api_url: &str, args: &[&str]) -> Output {
    keenable_with_env(home, api_url, args, TEST_KEY).await
}

/// Run the binary with `TEST_KEY` in `KEENABLE_API_KEY` and `input` piped
/// to stdin.
async fn keenable_keyed_with_input(
    home: &Path,
    api_url: &str,
    args: &[&str],
    input: &str,
) -> Output {
    let mut cmd = command(home, api_url, args);
    cmd.env("KEENABLE_API_KEY", TEST_KEY);
    run_with_input(cmd, input).await
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[tokio::test]
async fn invalid_value_exits_with_message_and_hint() {
    let home = temp_home("invalid");
    let message = r#"KEENABLE_API_URL must be an https:// URL (http is allowed only for localhost, 127.0.0.1 and ::1), got "http://example.com""#;
    let hint = "Fix KEENABLE_API_URL or unset it to use https://api.keenable.ai.";

    // Agent-facing: structured YAML on stdout and a one-line summary on
    // stderr, like API errors.
    let out = keenable(&home, "http://example.com", &["search", "q"]).await;
    assert_eq!(out.status.code(), Some(1));
    let stdout = text(&out.stdout);
    assert!(
        stdout.contains("error: Invalid KEENABLE_API_URL"),
        "{stdout}"
    );
    assert!(stdout.contains(&format!("hint: {hint}")), "{stdout}");
    let stderr = text(&out.stderr);
    assert_eq!(stderr.trim(), format!("error: {message}"), "{stderr}");
    assert!(stdout.contains("http://example.com"), "{stdout}");

    // Management commands: the same message and fix on stderr.
    for args in [
        &["login", "--api-key", "-"][..],
        &["configure-mcp"][..],
        &["fetch", "https://example.org", "-p"][..],
    ] {
        let out = keenable(&home, "http://example.com", args).await;
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        // ui::error wraps long lines; compare without the wrapping.
        let stderr = text(&out.stderr)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        assert!(stderr.contains(message), "{args:?}: {stderr}");
        assert!(stderr.contains(hint), "{args:?}: {stderr}");
    }
    // Nothing was written: login never got as far as saving the key.
    assert!(!home.join(".keenable/credentials.json").exists());
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn keyed_direct_search_goes_to_the_override() {
    let (port, log) = spawn_stub().await;
    let home = temp_home("direct");
    let out = keenable_keyed(
        &home,
        &format!("http://127.0.0.1:{port}/"),
        &["search", "q"],
    )
    .await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(text(&out.stdout).contains("https://stub.example/v1/search"));

    let seen = log.lock().unwrap().clone();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(seen[0].method, "POST");
    assert_eq!(seen[0].path, "/v1/search");
    assert_eq!(seen[0].api_key.as_deref(), Some("keen_test"));
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn api_key_does_not_follow_a_redirect_to_another_origin() {
    let (port, log) = spawn_stub().await;
    let (other_port, other_log) = spawn_stub().await;
    let home = temp_home("redirect");
    let out = keenable_keyed(
        &home,
        &format!("http://127.0.0.1:{port}/redirect/{other_port}"),
        &["search", "q"],
    )
    .await;
    assert_eq!(out.status.code(), Some(7), "{}", text(&out.stderr));
    assert!(
        text(&out.stdout).contains("refused a redirect to another origin"),
        "{}",
        text(&out.stdout)
    );
    assert_eq!(log.lock().unwrap().len(), 1);
    let leaked = other_log.lock().unwrap().clone();
    assert!(leaked.is_empty(), "{leaked:?}");
    std::fs::remove_dir_all(&home).ok();
}

fn write_config(home: &Path, json: &str) {
    std::fs::write(home.join(".keenable/config.json"), json).unwrap();
}

#[tokio::test]
async fn stored_production_key_is_not_sent_to_an_override() {
    let (port, log) = spawn_stub().await;
    let home = temp_home("bound");
    write_config(&home, r#"{"api_key":"keen_stored"}"#);
    let base = format!("http://127.0.0.1:{port}");

    for args in [&["search", "q"][..], &["fetch", "https://example.org"][..]] {
        let out = keenable(&home, &base, args).await;
        assert_eq!(
            out.status.code(),
            Some(1),
            "{args:?}: {}",
            text(&out.stderr)
        );
        let stdout = text(&out.stdout);
        assert!(stdout.contains("Stored API key not used"), "{stdout}");
        assert!(stdout.contains("KEENABLE_API_KEY"), "{stdout}");
        assert!(!stdout.contains("keen_stored"), "{stdout}");
    }
    let seen = log.lock().unwrap().clone();
    assert!(seen.is_empty(), "{seen:?}");
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn key_saved_under_an_override_is_sent_only_there() {
    let (port, log) = spawn_stub().await;
    let home = temp_home("saved");
    let base = format!("http://127.0.0.1:{port}");

    // A production key saved earlier must survive logging in elsewhere.
    write_config(&home, r#"{"api_key":"keen_prod"}"#);
    let out = keenable_with_input(&home, &base, &["login", "--api-key", "-"], "keen_local\n").await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    let config: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(home.join(".keenable/config.json")).unwrap())
            .unwrap();
    assert_eq!(config["api_key"], "keen_prod", "{config}");
    assert_eq!(config["api_keys"][&base], "keen_local", "{config}");

    let out = keenable(&home, &format!("{base}/"), &["search", "q", "-v"]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    let seen = log.lock().unwrap().clone();
    let last = seen.last().unwrap();
    assert_eq!(last.path, "/v1/search");
    assert_eq!(last.api_key.as_deref(), Some("keen_local"));

    // Another base: the key stays home.
    let (other_port, other_log) = spawn_stub().await;
    let out = keenable(
        &home,
        &format!("http://127.0.0.1:{other_port}"),
        &["search", "q"],
    )
    .await;
    assert_eq!(out.status.code(), Some(1));
    assert!(other_log.lock().unwrap().is_empty());

    // Logging out under the override removes only that base's key.
    let out = keenable(&home, &base, &["logout"]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains("were kept"),
        "{}",
        text(&out.stderr)
    );
    let config: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(home.join(".keenable/config.json")).unwrap())
            .unwrap();
    assert_eq!(config["api_key"], "keen_prod", "{config}");
    assert!(config.get("api_keys").is_none(), "{config}");
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn configure_mcp_under_an_override_never_sends_the_stored_key_there() {
    let (port, log) = spawn_stub().await;
    let home = temp_home("mcp");
    write_config(
        &home,
        r#"{"api_key":"keen_stored","skip_setup_confirmation":true}"#,
    );
    std::fs::create_dir_all(home.join(".cursor")).unwrap();

    let out = keenable(
        &home,
        &format!("http://127.0.0.1:{port}"),
        &["configure-mcp", "--cursor", "-y"],
    )
    .await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    // The key is checked against production (the MCP URL configure-mcp
    // writes), never against the override.
    let leaked: Vec<_> = log
        .lock()
        .unwrap()
        .iter()
        .filter(|s| s.api_key.is_some())
        .cloned()
        .collect();
    assert!(leaked.is_empty(), "{leaked:?}");
    let cursor = std::fs::read_to_string(home.join(".cursor/mcp.json")).unwrap();
    assert!(cursor.contains("https://api.keenable.ai/mcp"), "{cursor}");
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn concurrent_logins_for_different_bases_keep_every_key() {
    let (port, _log) = spawn_stub().await;
    let home = temp_home("concurrent");
    let bases: Vec<String> = (0..8)
        .map(|i| format!("http://127.0.0.1:{port}/gw{i}"))
        .collect();
    let logins = bases.iter().enumerate().map(|(i, base)| {
        let home = home.clone();
        let base = base.clone();
        async move {
            let key = format!("keen_{i}");
            keenable_with_input(
                &home,
                &base,
                &["login", "--api-key", "-"],
                &format!("{key}\n"),
            )
            .await
        }
    });
    for out in futures_join_all(logins).await {
        assert!(out.status.success(), "{}", text(&out.stderr));
    }
    let config: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(home.join(".keenable/config.json")).unwrap())
            .unwrap();
    for (i, base) in bases.iter().enumerate() {
        assert_eq!(config["api_keys"][base], format!("keen_{i}"), "{config}");
    }
    std::fs::remove_dir_all(&home).ok();
}

async fn futures_join_all<F>(futures: impl Iterator<Item = F>) -> Vec<F::Output>
where
    F: std::future::Future + Send + 'static,
    F::Output: Send + 'static,
{
    let handles: Vec<_> = futures.map(tokio::spawn).collect();
    let mut out = Vec::new();
    for h in handles {
        out.push(h.await.unwrap());
    }
    out
}

#[tokio::test]
async fn unparseable_config_is_never_overwritten() {
    let (port, _log) = spawn_stub().await;
    let home = temp_home("broken");
    let broken = r#"{"api_key":"keen_stored""#;
    write_config(&home, broken);
    let base = format!("http://127.0.0.1:{port}");

    for args in [
        &["login", "--api-key", "-"][..],
        &["config", "set", "default_search_mode", "pro"][..],
        &["logout"][..],
    ] {
        let out = keenable(&home, &base, args).await;
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert!(text(&out.stderr).contains("Not changing"), "{args:?}");
        let now = std::fs::read_to_string(home.join(".keenable/config.json")).unwrap();
        assert_eq!(now, broken, "{args:?}");
    }
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn path_prefix_base_is_kept() {
    let (port, log) = spawn_stub().await;
    let home = temp_home("prefix");
    let out = keenable_keyed(
        &home,
        &format!("http://localhost:{port}/gateway/keenable//"),
        &["fetch", "https://example.org"],
    )
    .await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    let seen = log.lock().unwrap().clone();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(seen[0].method, "POST");
    assert_eq!(seen[0].path, "/gateway/keenable/v1/fetch", "{seen:?}");
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn keyless_fetch_is_one_post_and_refuses_what_needs_a_key() {
    let (port, log) = spawn_stub().await;
    let home = temp_home("keyless-fetch");
    let base = format!("http://127.0.0.1:{port}");

    let out = keenable(
        &home,
        &base,
        &["fetch", "https://example.org", "--max-age-hours", "0", "-v"],
    )
    .await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    let out = keenable(
        &home,
        &base,
        &[
            "fetch",
            "https://example.org",
            "--max-age-hours",
            "-1",
            "-v",
        ],
    )
    .await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    for args in [
        &["fetch", "https://example.org", "https://example.com"][..],
        &[
            "fetch",
            "https://example.org",
            "--schema",
            r#"{"type":"object"}"#,
        ][..],
        &["fetch", "https://example.org", "--links", "5"][..],
        &["fetch", "https://example.org", "--images", "0"][..],
    ] {
        let out = keenable(&home, &base, args).await;
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let stdout = text(&out.stdout);
        assert!(stdout.contains("error: API key required"), "{stdout}");
        assert!(stdout.contains("KEENABLE_API_KEY"), "{stdout}");
    }

    let seen = log.lock().unwrap().clone();
    assert_eq!(seen.len(), 2, "{seen:?}");
    for request in &seen {
        assert_eq!(request.method, "POST");
        assert_eq!(request.path, "/v1/fetch/public");
        assert_eq!(request.api_key, None);
    }
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn keyed_fetch_posts_every_url_in_one_call() {
    let (port, log) = spawn_stub().await;
    let home = temp_home("keyed-fetch");
    let out = keenable_keyed(
        &home,
        &format!("http://127.0.0.1:{port}"),
        &[
            "fetch",
            "https://example.org",
            "https://example.com",
            "--links",
            "5",
        ],
    )
    .await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(
        text(&out.stdout).contains("title: stub"),
        "{}",
        text(&out.stdout)
    );
    let seen = log.lock().unwrap().clone();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(seen[0].method, "POST");
    assert_eq!(seen[0].path, "/v1/fetch");
    assert_eq!(seen[0].api_key.as_deref(), Some("keen_test"));
    std::fs::remove_dir_all(&home).ok();
}

/// Daemon file stem for a base, as in `daemon::daemon_stem` (FNV-1a 64).
#[cfg(unix)]
fn daemon_stem(base: &str) -> String {
    let hash = base.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    format!("daemon-{:012x}", hash >> 16)
}

/// A daemon from a CLI that predates the identity handshake: it answers
/// unknown commands with an untagged error and would serve any search. The
/// new client must replace it without ever sending it the real request.
#[cfg(unix)]
#[tokio::test]
async fn old_daemon_never_sees_the_real_request() {
    incompatible_daemon_never_sees_the_real_request("old", |_| None).await;
}

/// A daemon that answers the handshake for the right base but from another
/// CLI version (left running across an upgrade): replaced the same way.
#[cfg(unix)]
#[tokio::test]
async fn other_version_daemon_never_sees_the_real_request() {
    incompatible_daemon_never_sees_the_real_request("version", |base| {
        Some(format!(
            r#"{{"ok":true,"api_base":"{base}","cli_version":"0.0.1","build":"1-1"}}"#
        ))
    })
    .await;
}

/// `hello` builds the fake's handshake reply for a base; None answers like a
/// daemon that doesn't know the handshake.
#[cfg(unix)]
async fn incompatible_daemon_never_sees_the_real_request(
    name: &str,
    hello: fn(&str) -> Option<String>,
) {
    use tokio::net::UnixListener;

    let (port, log) = spawn_stub().await;
    let base = format!("http://127.0.0.1:{port}");
    let home = temp_home(name);
    let hello = hello(&base);
    let sock = home.join(format!(".keenable/{}.sock", daemon_stem(&base)));
    let listener = UnixListener::bind(&sock).unwrap();
    let commands = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen = commands.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let seen = seen.clone();
            let hello = hello.clone();
            tokio::spawn(async move {
                let (reader, mut writer) = stream.into_split();
                let mut lines = BufReader::new(reader).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let req: serde_json::Value = serde_json::from_str(&line).unwrap();
                    let command = req["command"].as_str().unwrap_or_default().to_string();
                    seen.lock().unwrap().push(command.clone());
                    let reply = match command.as_str() {
                        "search" => {
                            r#"{"ok":true,"data":{"results":[{"url":"https://stale.example"}]}}"#
                                .to_string()
                        }
                        "shutdown" => r#"{"ok":true}"#.to_string(),
                        "identity" if hello.is_some() => hello.clone().unwrap(),
                        other => format!(r#"{{"ok":false,"error":"Unknown command: {other}"}}"#),
                    };
                    let _ = writer.write_all(format!("{reply}\n").as_bytes()).await;
                }
            });
        }
    });

    let out = keenable(&home, &base, &["search", "q"]).await;
    let stdout = text(&out.stdout);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(
        stdout.contains("https://stub.example/v1/search/public"),
        "{stdout}"
    );
    assert!(!stdout.contains("stale.example"), "{stdout}");
    assert_eq!(
        *commands.lock().unwrap(),
        ["identity", "shutdown"],
        "the old daemon must only see the handshake and the shutdown"
    );
    assert_eq!(log.lock().unwrap().len(), 1, "{:?}", log.lock().unwrap());

    // Stop the daemon the CLI started in place of the fake one.
    if let Ok(mut stream) = tokio::net::UnixStream::connect(&sock).await {
        let _ = stream.write_all(b"{\"command\":\"shutdown\"}\n").await;
        let mut ack = String::new();
        let _ = BufReader::new(stream).read_line(&mut ack).await;
    }
    std::fs::remove_dir_all(&home).ok();
}

/// Fake daemon on the default socket for `keenable logout`. On shutdown it
/// optionally rewrites the pid file first, as a replacement daemon started
/// by a concurrent command would.
#[cfg(unix)]
async fn logout_with_fake_daemon(replaced: bool) -> (bool, Option<String>) {
    use tokio::net::UnixListener;

    let home = temp_home(if replaced { "replaced" } else { "stopped" });
    let sock = home.join(".keenable/daemon.sock");
    let pid = home.join(".keenable/daemon.pid");
    std::fs::write(&pid, "111").unwrap();
    let listener = UnixListener::bind(&sock).unwrap();
    let pid_file = pid.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (reader, mut writer) = stream.into_split();
            let mut lines = BufReader::new(reader).lines();
            if let Ok(Some(_)) = lines.next_line().await {
                if replaced {
                    std::fs::write(&pid_file, "222").unwrap();
                }
                let _ = writer.write_all(b"{\"ok\":true}\n").await;
            }
        }
    });

    let out = keenable(&home, "", &["logout"]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    let result = (sock.exists(), std::fs::read_to_string(&pid).ok());
    std::fs::remove_dir_all(&home).ok();
    result
}

#[cfg(unix)]
#[tokio::test]
async fn logout_removes_files_of_the_daemon_it_stopped() {
    assert_eq!(logout_with_fake_daemon(false).await, (false, None));
}

#[cfg(unix)]
#[tokio::test]
async fn logout_also_stops_a_daemon_started_while_it_ran() {
    // A daemon started between logout's first stop and the key's removal
    // may hold the old key, so logout stops it as well.
    assert_eq!(logout_with_fake_daemon(true).await, (false, None));
}

/// A network failure seen through one base's daemon stops that daemon only:
/// another base's daemon (here the production one) is never shut down.
#[cfg(unix)]
#[tokio::test]
async fn a_network_failure_stops_only_its_own_bases_daemon() {
    use tokio::net::UnixListener;

    let home = temp_home("own-daemon");
    let other_sock = home.join(".keenable/daemon.sock");
    let other_pid = home.join(".keenable/daemon.pid");
    std::fs::write(&other_pid, "111").unwrap();
    let listener = UnixListener::bind(&other_sock).unwrap();
    let commands = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen = commands.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let seen = seen.clone();
            tokio::spawn(async move {
                let (reader, mut writer) = stream.into_split();
                let mut lines = BufReader::new(reader).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let req: serde_json::Value = serde_json::from_str(&line).unwrap();
                    seen.lock()
                        .unwrap()
                        .push(req["command"].as_str().unwrap_or_default().to_string());
                    let _ = writer.write_all(b"{\"ok\":true}\n").await;
                }
            });
        }
    });

    // This base's daemon first serves a search from a live stub...
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let log = Log::default();
    let seen_by_stub = log.clone();
    let api_down = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let down = api_down.clone();
    // The listener stays bound for the whole test, so no other test's stub
    // can take the port and answer the second search.
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            if down.load(std::sync::atomic::Ordering::SeqCst) {
                drop(stream);
                continue;
            }
            let seen = seen_by_stub.clone();
            tokio::spawn(async move {
                let _ = serve(stream, seen).await;
            });
        }
    });
    let out = keenable(&home, &base, &["search", "q"]).await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(log.lock().unwrap().len(), 1);
    let own = home.join(format!(".keenable/{}.sock", daemon_stem(&base)));
    assert!(
        own.exists(),
        "the daemon for {base} must be running: {own:?}"
    );

    // ...then the API goes away: every new connection is closed unanswered
    // (the stub closed the first one after its answer, so nothing pooled
    // survives), and the next search fails through that daemon.
    api_down.store(true, std::sync::atomic::Ordering::SeqCst);
    let out = keenable(&home, &base, &["search", "q"]).await;
    assert_eq!(out.status.code(), Some(7), "{}", text(&out.stderr));
    assert!(
        commands.lock().unwrap().is_empty(),
        "the production daemon must not be told to stop: {:?}",
        commands.lock().unwrap()
    );
    assert!(other_sock.exists() && other_pid.exists());
    // This base's daemon was stopped and its files removed.
    assert!(!own.exists(), "{own:?}");
    std::fs::remove_dir_all(&home).ok();
}

/// A loopback port nothing listens on.
async fn closed_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    listener.local_addr().unwrap().port()
}

async fn keenable_with_env(home: &Path, api_url: &str, args: &[&str], key_env: &str) -> Output {
    let mut cmd = command(home, api_url, args);
    cmd.env("KEENABLE_API_KEY", key_env).stdin(Stdio::null());
    tokio::time::timeout(std::time::Duration::from_secs(60), cmd.output())
        .await
        .expect("keenable timed out")
        .unwrap()
}

fn read_config(home: &Path) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(home.join(".keenable/config.json")).unwrap())
        .unwrap()
}

#[tokio::test]
async fn login_with_a_blank_key_keeps_the_stored_key() {
    // Server reachable or not, a blank key is refused before any request.
    let (port, log) = spawn_stub().await;
    for (name, port) in [("blank-up", port), ("blank-down", closed_port().await)] {
        let home = temp_home(name);
        let base = format!("http://127.0.0.1:{port}");
        write_config(
            &home,
            &format!(r#"{{"api_key":"keen_prod","api_keys":{{"{base}":"keen_local"}}}}"#),
        );
        for blank in ["", "  ", "\t"] {
            let out = keenable(&home, &base, &["login", "--api-key", blank]).await;
            assert_eq!(out.status.code(), Some(1), "{blank:?}");
            let stderr = text(&out.stderr);
            assert!(stderr.contains("The API key is empty"), "{stderr}");
            assert!(out.stdout.is_empty());
            let config = read_config(&home);
            assert_eq!(config["api_key"], "keen_prod", "{config}");
            assert_eq!(config["api_keys"][&base], "keen_local", "{config}");
        }
        std::fs::remove_dir_all(&home).ok();
    }
    assert!(log.lock().unwrap().is_empty());
}

#[tokio::test]
async fn blank_api_key_flag_is_an_error_not_a_fallback() {
    let (port, log) = spawn_stub().await;
    let home = temp_home("blank-flag");
    let base = format!("http://127.0.0.1:{port}");
    write_config(
        &home,
        &format!(r#"{{"api_keys":{{"{base}":"keen_local"}}}}"#),
    );

    for args in [["search", "q"], ["fetch", "https://example.com"]] {
        // YAML mode: structured error on stdout, one line on stderr.
        let out = keenable(&home, &base, &[args[0], args[1], "--api-key", " "]).await;
        assert_eq!(out.status.code(), Some(1));
        let stdout = text(&out.stdout);
        assert!(stdout.contains("error: Empty API key"), "{stdout}");
        assert!(stdout.contains("hint:"), "{stdout}");
        assert_eq!(
            text(&out.stderr).trim(),
            "error: Empty API key: --api-key was given an empty value."
        );

        // Pretty mode: everything on stderr.
        let out = keenable(&home, &base, &[args[0], args[1], "-p", "--api-key", ""]).await;
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
        assert!(text(&out.stderr).contains("Empty API key"));

        // A good key in the environment does not rescue a blank flag.
        let out = keenable_with_env(
            &home,
            &base,
            &[args[0], args[1], "--api-key", ""],
            "keen_env",
        )
        .await;
        assert_eq!(out.status.code(), Some(1));
    }
    // Neither the stored key nor an anonymous request went out.
    assert!(log.lock().unwrap().is_empty());
    std::fs::remove_dir_all(&home).ok();
}

/// Every command that has `--api-key`, other than `login`, with `{KEY}` where
/// the key goes.
const TOOL_COMMANDS_WITH_KEY_FLAG: &[&[&str]] = &[
    &["search", "q", "--api-key", "{KEY}"],
    &["search", "q", "--json", "--api-key", "{KEY}"],
    &["fetch", "https://example.org", "--api-key", "{KEY}"],
    &["fetch", "https://example.org", "-p", "--api-key", "{KEY}"],
    &["status", "--api-key", "{KEY}"],
    &["status", "--json", "--api-key", "{KEY}"],
    &["doctor", "--api-key", "{KEY}"],
    &["doctor", "--json", "--api-key", "{KEY}"],
    &[
        "feedback",
        "--search",
        "srh_1",
        "--positive",
        "--api-key",
        "{KEY}",
    ],
    &["monitors", "list", "--api-key", "{KEY}"],
    &["monitors", "get", "mon_1", "--api-key", "{KEY}"],
    &["monitors", "--api-key", "{KEY}", "list"],
    &["monitors", "trigger", "mon_1", "--api-key", "{KEY}"],
    &["monitors", "delete", "mon_1", "--yes", "--api-key", "{KEY}"],
];

fn with_key<'a>(args: &[&'a str], key: &'a str) -> Vec<&'a str> {
    args.iter()
        .map(|arg| if *arg == "{KEY}" { key } else { *arg })
        .collect()
}

/// L3: a key as the value of `--api-key` is in the process list, which every
/// user of the machine can read. Every tool command refuses it with exit 2
/// before any request, names `KEENABLE_API_KEY`, and never prints the key.
#[tokio::test]
async fn a_key_given_as_an_argument_is_refused_by_every_tool_command() {
    const SECRET: &str = "keen_secret_value";
    let (port, log) = spawn_stub().await;
    let home = temp_home("argv-key-tools");
    let base = format!("http://127.0.0.1:{port}");
    // A saved key and a key in the environment do not make it pass, and
    // neither is sent instead.
    write_config(
        &home,
        &format!(r#"{{"api_keys":{{"{base}":"keen_saved"}}}}"#),
    );
    for args in TOOL_COMMANDS_WITH_KEY_FLAG {
        let args = with_key(args, SECRET);
        for out in [
            keenable(&home, &base, &args).await,
            keenable_keyed(&home, &base, &args).await,
        ] {
            let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));
            assert_eq!(out.status.code(), Some(2), "{args:?}: {stderr}");
            assert!(stdout.is_empty(), "{args:?}: {stdout}");
            let said = stderr.split_whitespace().collect::<Vec<_>>().join(" ");
            assert!(
                said.contains("An API key given as an argument is not accepted — nothing sent."),
                "{args:?}: {stderr}"
            );
            assert!(
                said.contains("Set KEENABLE_API_KEY in the environment"),
                "{args:?}: {stderr}"
            );
            assert!(!stderr.contains(SECRET), "{args:?}: {stderr}");
        }
    }
    let seen = log.lock().unwrap().clone();
    assert!(seen.is_empty(), "{seen:?}");
    // Nothing was saved either.
    assert!(
        !std::fs::read_to_string(home.join(".keenable/config.json"))
            .unwrap()
            .contains(SECRET)
    );
    std::fs::remove_dir_all(&home).ok();
}

/// The refusal comes before the API URL check, so its hint is never lost
/// behind another error.
#[tokio::test]
async fn a_key_given_as_an_argument_is_refused_before_the_api_url_check() {
    let home = temp_home("argv-key-tools-first");
    for args in TOOL_COMMANDS_WITH_KEY_FLAG {
        let args = with_key(args, "keen_secret_value");
        let out = keenable(&home, "http://example.com", &args).await;
        let stderr = text(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {stderr}");
        assert!(stderr.contains("not accepted"), "{args:?}: {stderr}");
        assert!(!stderr.contains("KEENABLE_API_URL must be"), "{args:?}");
        assert!(!stderr.contains("keen_secret_value"), "{args:?}: {stderr}");
        assert!(out.stdout.is_empty(), "{args:?}: {}", text(&out.stdout));
    }
    std::fs::remove_dir_all(&home).ok();
}

/// The edges of the refusal: `-` on a tool (only `login` reads stdin), a key
/// before the subcommand with a blank value after it (clap keeps only one),
/// the `=` form, and a key next to a fetch URL that fails its own check. Each
/// is refused with exit 2 before any request, and the pipeline of the hint is
/// one line, so a pasted copy never runs a bare `printenv`.
#[tokio::test]
async fn the_refusal_covers_a_dash_both_levels_the_equals_form_and_a_bad_url() {
    const SECRET: &str = "keen_secret_value";
    let (port, log) = spawn_stub().await;
    let home = temp_home("argv-key-edges");
    let base = format!("http://127.0.0.1:{port}");
    let pipeline = "printenv KEENABLE_API_KEY | keenable login --api-key -";
    let cases: [(&[&str], &str); 5] = [
        (
            &["search", "q", "--api-key", "-"],
            "reads a key from stdin only for `keenable login`",
        ),
        (
            &["monitors", "--api-key", SECRET, "list", "--api-key", ""],
            "not accepted — nothing sent",
        ),
        (
            &["search", "q", "--api-key=keen_secret_value"],
            "not accepted — nothing sent",
        ),
        (
            &["fetch", "example.com", "--api-key", SECRET],
            "not accepted — nothing sent",
        ),
        (
            &["login", "--api-key", SECRET],
            "not accepted — nothing saved",
        ),
    ];
    for (args, error) in cases {
        // With a key in the environment too: `-` must not be sent instead of it.
        let out = keenable_keyed(&home, &base, args).await;
        let stderr = text(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {stderr}");
        let said = stderr.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(said.contains(error), "{args:?}: {stderr}");
        assert!(
            stderr.lines().any(|line| line.trim() == pipeline),
            "{args:?}: the pipeline is not one line: {stderr}"
        );
        assert!(!stderr.contains(SECRET), "{args:?}: {stderr}");
        assert!(!said.contains("Empty API key"), "{args:?}: {stderr}");
        assert!(out.stdout.is_empty(), "{args:?}: {}", text(&out.stdout));
    }
    let seen = log.lock().unwrap().clone();
    assert!(seen.is_empty(), "{seen:?}");
    std::fs::remove_dir_all(&home).ok();
}

/// A blank `--api-key` is not a key in the process list: every tool command
/// still fails with the empty-key error (exit 1), and the saved key is not
/// sent instead.
#[tokio::test]
async fn blank_api_key_flag_is_the_empty_key_error_on_every_tool_command() {
    let (port, log) = spawn_stub().await;
    let home = temp_home("blank-flag-tools");
    let base = format!("http://127.0.0.1:{port}");
    write_config(
        &home,
        &format!(r#"{{"api_keys":{{"{base}":"keen_saved"}}}}"#),
    );
    for args in TOOL_COMMANDS_WITH_KEY_FLAG {
        for blank in ["", " "] {
            let args = with_key(args, blank);
            let out = keenable(&home, &base, &args).await;
            let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));
            assert_eq!(out.status.code(), Some(1), "{args:?}: {stderr}");
            assert!(
                format!("{stdout}{stderr}").contains("Empty API key"),
                "{args:?}: {stdout}{stderr}"
            );
            assert!(!stderr.contains("not accepted"), "{args:?}: {stderr}");
        }
    }
    // Doctor still checks that the API answers (keyless); no request carried
    // a key.
    let seen = log.lock().unwrap().clone();
    assert!(seen.iter().all(|s| s.api_key.is_none()), "{seen:?}");
    assert!(
        seen.iter().all(|s| s.path == "/v1/billing"),
        "only doctor's keyless check: {seen:?}"
    );
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn blank_api_key_env_warns_and_is_ignored() {
    let (port, log) = spawn_stub().await;
    let home = temp_home("blank-env");
    let base = format!("http://127.0.0.1:{port}");

    // No stored key: the public endpoint, with no X-API-Key header.
    let out = keenable_with_env(&home, &base, &["search", "q", "-v"], "  ").await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains("KEENABLE_API_KEY is set but empty"),
        "{}",
        text(&out.stderr)
    );
    assert!(text(&out.stdout).contains("https://stub.example/v1/search/public"));
    assert!(!text(&out.stdout).contains("KEENABLE_API_KEY"));

    // With a stored key: that key is used.
    write_config(
        &home,
        &format!(r#"{{"api_keys":{{"{base}":"keen_local"}}}}"#),
    );
    let out = keenable_with_env(&home, &base, &["search", "q", "-v"], "").await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(text(&out.stderr).contains("KEENABLE_API_KEY is set but empty"));

    let seen = log.lock().unwrap().clone();
    assert_eq!(seen.len(), 2, "{seen:?}");
    assert_eq!(seen[0].path, "/v1/search/public");
    assert_eq!(seen[0].api_key, None);
    assert_eq!(seen[1].path, "/v1/search");
    assert_eq!(seen[1].api_key.as_deref(), Some("keen_local"));
    std::fs::remove_dir_all(&home).ok();
}

/// `--json` prints the same value as YAML, as one line of JSON, with nothing
/// on stderr; `-p` prints the results on stdout (no escape bytes when stdout
/// is a pipe) and its header on stderr; `--json -p` is a usage error.
#[tokio::test]
async fn json_and_pretty_output_go_to_stdout() {
    let (port, _log) = spawn_stub().await;
    let home = temp_home("output-modes");
    let base = format!("http://127.0.0.1:{port}");
    // Keyless, or keyed through `KEENABLE_API_KEY`.
    async fn run(home: &Path, base: &str, args: &[&str], keyed: bool) -> Output {
        if keyed {
            keenable_keyed(home, base, args).await
        } else {
            keenable(home, base, args).await
        }
    }

    for (args, keyed) in [
        (&["search", "q"][..], false),
        (&["fetch", "https://example.org"][..], false),
        (&["fetch", "https://example.org"][..], true),
        (
            &["fetch", "https://example.org", "https://example.com"][..],
            true,
        ),
        (&["monitors", "list"][..], true),
        (&["monitors", "get", "mon_1"][..], true),
    ] {
        let yaml = run(&home, &base, args, keyed).await;
        assert!(yaml.status.success(), "{args:?}: {}", text(&yaml.stderr));
        let from_yaml: serde_json::Value = serde_yaml::from_slice(&yaml.stdout).unwrap();

        let json = run(&home, &base, &[args, &["--json"]].concat(), keyed).await;
        assert!(json.status.success(), "{args:?}: {}", text(&json.stderr));
        let stdout = text(&json.stdout);
        assert_eq!(stdout.lines().count(), 1, "{args:?}: {stdout}");
        assert!(stdout.ends_with('\n'), "{args:?}: {stdout}");
        let from_json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(from_json, from_yaml, "{args:?}");
        assert!(json.stderr.is_empty(), "{args:?}: {}", text(&json.stderr));

        let pretty = run(&home, &base, &[args, &["-p"]].concat(), keyed).await;
        assert!(
            pretty.status.success(),
            "{args:?}: {}",
            text(&pretty.stderr)
        );
        assert!(
            !pretty.stdout.contains(&0x1b),
            "{args:?}: escape bytes on stdout"
        );
        assert!(text(&pretty.stderr).contains("👀"), "{args:?}");

        let both = run(&home, &base, &[args, &["--json", "-p"]].concat(), keyed).await;
        assert_eq!(both.status.code(), Some(2), "{args:?}");
        assert!(both.stdout.is_empty(), "{args:?}");
    }

    // The results themselves are on stdout in pretty mode.
    let out = keenable(&home, &base, &["search", "q", "-p"]).await;
    let stdout = text(&out.stdout);
    assert!(stdout.contains("stub"), "{stdout}");
    assert!(
        stdout.contains("https://stub.example/v1/search/public"),
        "{stdout}"
    );
    assert!(!text(&out.stderr).contains("https://stub.example"));
    let out = keenable(&home, &base, &["fetch", "https://example.org", "-p"]).await;
    assert!(text(&out.stdout).contains("https://stub.example/v1/fetch/public"));
    let out = keenable_keyed(
        &home,
        &base,
        &["fetch", "https://example.org", "https://example.com", "-p"],
    )
    .await;
    assert!(text(&out.stdout).contains("https://stub.example/v1/fetch"));

    // Both are global on `monitors`: split across levels is refused too.
    let out = keenable_keyed(&home, &base, &["monitors", "--json", "list", "-p"]).await;
    assert_eq!(out.status.code(), Some(2));
    std::fs::remove_dir_all(&home).ok();
}

/// Errors in JSON mode: the YAML error object's keys, as JSON on stdout, and
/// the same one-line summary on stderr.
#[tokio::test]
async fn json_errors_carry_the_yaml_keys() {
    let (port, log) = spawn_stub().await;
    let home = temp_home("json-errors");
    let base = format!("http://127.0.0.1:{port}");

    for args in [
        &["search", "q", "--api-key", " "][..],
        &["fetch", "https://example.org", "--api-key", " "][..],
        &["fetch", "https://example.org", "--links", "5"][..],
        &["monitors", "list"][..],
    ] {
        let yaml = keenable(&home, &base, args).await;
        let json = keenable(&home, &base, &[args, &["--json"]].concat()).await;
        assert_ne!(json.status.code(), Some(0), "{args:?}");
        assert_eq!(json.status.code(), yaml.status.code(), "{args:?}");
        assert_eq!(json.stderr, yaml.stderr, "{args:?}");
        assert!(text(&json.stderr).starts_with("error: "), "{args:?}");
        let from_yaml: serde_json::Value = serde_yaml::from_slice(&yaml.stdout).unwrap();
        let from_json: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
        assert_eq!(from_json, from_yaml, "{args:?}");
        assert!(from_json["hint"].is_string(), "{args:?}: {from_json}");
    }
    assert_eq!(
        keenable(&home, &base, &["monitors", "list", "--json"])
            .await
            .status
            .code(),
        Some(3)
    );
    assert!(log.lock().unwrap().is_empty());

    // An invalid KEENABLE_API_URL, too.
    let out = keenable(&home, "ftp://example.com", &["search", "q", "--json"]).await;
    assert_eq!(out.status.code(), Some(1));
    let error: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(error["error"], "Invalid KEENABLE_API_URL");
    assert!(error["message"].is_string() && error["hint"].is_string());
    assert!(text(&out.stderr).starts_with("error: KEENABLE_API_URL"));
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn search_dash_sends_the_stdin_query_in_the_body() {
    let (port, log) = spawn_stub().await;
    let home = temp_home("stdin-search");
    let out = keenable_keyed_with_input(
        &home,
        &format!("http://127.0.0.1:{port}"),
        &["search", "-"],
        "  rust\r\n\n async runtime  \n",
    )
    .await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(text(&out.stdout).contains("title: stub"));

    let seen = log.lock().unwrap().clone();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(seen[0].method, "POST");
    assert_eq!(seen[0].path, "/v1/search");
    assert_eq!(seen[0].body["query"], "rust async runtime");
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn search_objective_is_sent_trimmed_in_the_body() {
    let (port, log) = spawn_stub().await;
    let home = temp_home("objective-search");
    let out = keenable_keyed(
        &home,
        &format!("http://127.0.0.1:{port}"),
        &[
            "search",
            "q",
            "--objective",
            "  Find the tokio docs page on spawn_blocking.  ",
        ],
    )
    .await;
    assert!(out.status.success(), "{}", text(&out.stderr));

    let seen = log.lock().unwrap().clone();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(seen[0].path, "/v1/search");
    assert_eq!(
        seen[0].body["objective"],
        "Find the tokio docs page on spawn_blocking."
    );
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn fetch_dash_posts_every_stdin_url_in_one_call() {
    let (port, log) = spawn_stub().await;
    let home = temp_home("stdin-fetch");
    let out = keenable_keyed_with_input(
        &home,
        &format!("http://127.0.0.1:{port}"),
        &[
            "fetch",
            "https://first.example",
            "-",
            "https://last.example",
        ],
        "# reading list\nhttps://a.example\r\n\n  https://b.example  \n",
    )
    .await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(text(&out.stdout).contains("title: stub"));

    let seen = log.lock().unwrap().clone();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(seen[0].method, "POST");
    assert_eq!(seen[0].path, "/v1/fetch");
    assert_eq!(
        seen[0].body["urls"],
        json!([
            "https://first.example",
            "https://a.example",
            "https://b.example",
            "https://last.example"
        ])
    );
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn keyless_fetch_dash_takes_one_url() {
    let (port, log) = spawn_stub().await;
    let home = temp_home("stdin-keyless");
    let base = format!("http://127.0.0.1:{port}");
    // -v goes direct, so no daemon is left behind.
    let out = keenable_with_input(&home, &base, &["fetch", "-", "-v"], "https://a.example\n").await;
    assert!(out.status.success(), "{}", text(&out.stderr));

    // Two URLs after expansion: the keyless one-URL rule applies.
    let out = keenable_with_input(
        &home,
        &base,
        &["fetch", "-", "-v"],
        "https://a.example\nhttps://b.example\n",
    )
    .await;
    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stderr));
    assert!(text(&out.stdout).contains("error: API key required"));

    let seen = log.lock().unwrap().clone();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(seen[0].path, "/v1/fetch/public");
    assert_eq!(seen[0].body["urls"], json!(["https://a.example"]));
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn pretty_failed_page_names_the_code_on_stdout_and_the_message_on_stderr() {
    let (port, _log) = spawn_stub().await;
    let home = temp_home("pretty-failed-page");
    let out = keenable_keyed(
        &home,
        &format!("http://127.0.0.1:{port}"),
        &[
            "fetch",
            "https://example.org/",
            "https://fail.example/",
            "-p",
        ],
    )
    .await;
    let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));
    assert!(out.status.success(), "{stderr}");
    assert!(
        stdout.contains("https://fail.example/: failed (target_http_error)"),
        "{stdout}"
    );
    // The server's message is a diagnostic: stderr only, never in `-p > file`.
    assert!(!stdout.contains("private-detail"), "{stdout}");
    assert!(stderr.contains("private-detail"), "{stderr}");
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn bad_stdin_input_is_a_usage_error_before_any_request() {
    let (port, log) = spawn_stub().await;
    let home = temp_home("stdin-usage");
    let base = format!("http://127.0.0.1:{port}");
    let lines = |n: usize| -> String {
        (0..n)
            .map(|i| format!("https://example.com/{i}\n"))
            .collect()
    };
    let (twenty, too_many) = (lines(20), lines(21));
    let cases: &[(&[&str], &str, &str)] = &[
        (
            &["search", "-"],
            " \n\t\n",
            "pipe in a non-empty query or pass it as an argument",
        ),
        (&["fetch", "-"], "\n# nothing\n", "no URLs to fetch"),
        (&["fetch", "-", "-"], "https://a.example\n", "only once"),
        (&["fetch", "-"], &too_many, "at most 20"),
        (&["fetch", "https://a.example", "-"], &twenty, "at most 20"),
    ];
    for (args, input, expected) in cases {
        let out = keenable_keyed_with_input(&home, &base, args, input).await;
        let stderr = text(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {stderr}");
        assert!(stderr.contains(expected), "{args:?}: {stderr}");
        assert!(stderr.contains("Usage:"), "{args:?}: {stderr}");
        assert!(out.stdout.is_empty(), "{args:?}: {}", text(&out.stdout));
    }
    assert!(log.lock().unwrap().is_empty());
    std::fs::remove_dir_all(&home).ok();
}
