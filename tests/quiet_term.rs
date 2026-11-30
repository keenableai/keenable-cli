//! `-q` / `--quiet` and `TERM=dumb`, end to end: the built binary against a
//! loopback stub API. No request leaves the machine.
//!
//! Quiet drops the stderr noise of search, fetch and monitors (the pretty
//! header, warnings, hints, notes, the balance line) and keeps errors, exit
//! codes, stdout and the one-time webhook secret. `TERM=dumb` (without
//! `CLICOLOR_FORCE`) means no escape bytes on either stream, even with a
//! terminal on stdout.

mod common;

use common::{KEY, json_out, run_keenable, spawn_stub, temp_home, text};
use serde_json::json;

/// A search answer with a deprecation warning and a balance.
fn search_body() -> String {
    json!({
        "results": [{"title": "T", "url": "https://stub.example/r", "snippet": "s"}],
        "warnings": [{"code": "deprecated_param", "message": "safety_mode is deprecated"}],
        "usage": {"credits_remaining": 42}
    })
    .to_string()
}

async fn search_stub() -> String {
    let (port, _) = spawn_stub(vec![("/v1/search", 200, search_body())]).await;
    format!("http://127.0.0.1:{port}")
}

#[tokio::test]
async fn pretty_search_without_quiet_prints_the_header_warning_and_balance() {
    let url = search_stub().await;
    let home = temp_home("quiet", "loud");
    let out = run_keenable(&home, &url, &["search", "q", "-p"], Some(KEY), &[]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    let stderr = text(&out.stderr);
    assert!(stderr.contains("keenable search"), "{stderr}");
    assert!(stderr.contains("safety_mode is deprecated"), "{stderr}");
    assert!(stderr.contains("Credits left: 42"), "{stderr}");
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn quiet_pretty_search_keeps_the_results_and_prints_nothing_on_stderr() {
    let url = search_stub().await;
    let home = temp_home("quiet", "pretty");
    for flag in ["-q", "--quiet"] {
        let out = run_keenable(&home, &url, &["search", "q", "-p", flag], Some(KEY), &[]).await;
        assert!(out.status.success(), "{}", text(&out.stderr));
        assert_eq!(text(&out.stderr), "", "{flag}");
        assert!(text(&out.stdout).contains("https://stub.example/r"));
    }
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn quiet_yaml_search_drops_the_warning_lines_but_not_the_answer() {
    let url = search_stub().await;
    let home = temp_home("quiet", "yaml");
    let out = run_keenable(&home, &url, &["search", "q"], Some(KEY), &[]).await;
    assert!(text(&out.stderr).contains("warning: safety_mode is deprecated"));
    let out = run_keenable(&home, &url, &["search", "q", "-q"], Some(KEY), &[]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(text(&out.stderr), "");
    // The warnings stay in the answer itself.
    let stdout = text(&out.stdout);
    assert!(stdout.contains("safety_mode is deprecated"), "{stdout}");
    assert!(stdout.contains("https://stub.example/r"), "{stdout}");
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn quiet_drops_the_missing_field_warning() {
    let url = search_stub().await;
    let home = temp_home("quiet", "fields");
    let args = ["search", "q", "--fields", "url,nope"];
    let out = run_keenable(&home, &url, &args, Some(KEY), &[]).await;
    assert!(text(&out.stderr).contains("warning: field \"nope\""));
    let mut quiet = args.to_vec();
    quiet.push("-q");
    let out = run_keenable(&home, &url, &quiet, Some(KEY), &[]).await;
    assert!(out.status.success());
    assert_eq!(text(&out.stderr), "");
    assert_eq!(
        json_out(&out)["results"][0]["url"],
        "https://stub.example/r"
    );
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn quiet_keeps_errors_their_hints_and_exit_codes() {
    let body = json!({
        "error": "Invalid API key",
        "message": "The API key is not valid",
        "type": "authentication_error",
        "code": "invalid_api_key"
    })
    .to_string();
    let (port, _) = spawn_stub(vec![("/v1/search", 401, body)]).await;
    let url = format!("http://127.0.0.1:{port}");
    let home = temp_home("quiet", "error");

    let out = run_keenable(&home, &url, &["search", "q", "-q"], Some(KEY), &[]).await;
    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).starts_with("error: "),
        "{}",
        text(&out.stderr)
    );
    assert!(text(&out.stdout).contains("invalid_api_key"));

    let out = run_keenable(&home, &url, &["search", "q", "-q", "-p"], Some(KEY), &[]).await;
    assert_eq!(out.status.code(), Some(3));
    let stderr = text(&out.stderr);
    assert!(!stderr.contains("👀"), "no header: {stderr}");
    assert!(stderr.contains("Invalid API key"), "{stderr}");
    // The error's own hint and request id are part of the error.
    assert!(stderr.contains("keenable login"), "{stderr}");
    assert!(stderr.contains("Request ID: req_stub"), "{stderr}");
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn quiet_drops_the_retry_notice() {
    // The common stub answers every request alike: a 503 each time.
    let (port, log) = spawn_stub(vec![("/v1/search", 503, "{}".into())]).await;
    let url = format!("http://127.0.0.1:{port}");
    let home = temp_home("quiet", "retry");
    let args = ["search", "q", "--json", "--retries", "1", "-q"];
    let out = run_keenable(&home, &url, &args, Some(KEY), &[]).await;
    assert_eq!(out.status.code(), Some(9), "{}", text(&out.stderr));
    assert_eq!(log.lock().unwrap().len(), 2, "it still retried");
    let stderr = text(&out.stderr);
    assert!(!stderr.contains("warning:"), "{stderr}");
    assert!(stderr.starts_with("error: "), "{stderr}");
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn quiet_never_drops_the_webhook_secret() {
    let monitor = json!({
        "id": "mon_1",
        "name": "n",
        "status": "active",
        "webhook": {"url": "https://example.com/hook", "secret": "whsec_once"}
    })
    .to_string();
    let (port, _) = spawn_stub(vec![("/v1/monitors", 201, monitor)]).await;
    let url = format!("http://127.0.0.1:{port}");
    let home = temp_home("quiet", "secret");
    let create = [
        "monitors",
        "create",
        "topic",
        "--webhook",
        "https://example.com/hook",
    ];

    let mut args = create.to_vec();
    args.extend(["--fields", "id", "-q"]);
    let out = run_keenable(&home, &url, &args, Some(KEY), &[]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(text(&out.stderr).contains("webhook secret: whsec_once"));
    assert!(!text(&out.stdout).contains("whsec_once"));

    let mut args = create.to_vec();
    args.extend(["-p", "-q"]);
    let out = run_keenable(&home, &url, &args, Some(KEY), &[]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    let stderr = text(&out.stderr);
    assert!(stderr.contains("Webhook secret: whsec_once"), "{stderr}");
    assert!(!stderr.contains("👀"), "no header: {stderr}");
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn quiet_is_global_on_monitors() {
    let (port, _) = spawn_stub(vec![(
        "/v1/monitors",
        200,
        json!({"data": [], "has_more": false}).to_string(),
    )])
    .await;
    let url = format!("http://127.0.0.1:{port}");
    let home = temp_home("quiet", "monitors");
    for args in [
        ["monitors", "-q", "list", "-p"],
        ["monitors", "list", "-p", "-q"],
    ] {
        let out = run_keenable(&home, &url, &args, Some(KEY), &[]).await;
        assert!(out.status.success(), "{}", text(&out.stderr));
        assert_eq!(text(&out.stderr), "", "{args:?}");
    }
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn management_commands_have_no_quiet_flag() {
    let home = temp_home("quiet", "config");
    let out = run_keenable(&home, "http://127.0.0.1:9", &["config", "-q"], None, &[]).await;
    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stderr));
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn term_dumb_with_piped_output_has_no_escape_bytes() {
    let url = search_stub().await;
    let home = temp_home("term", "piped");
    let out = run_keenable(
        &home,
        &url,
        &["search", "q", "-p"],
        Some(KEY),
        &[("TERM", "dumb"), ("NO_COLOR", "")],
    )
    .await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(!out.stdout.contains(&0x1b) && !out.stderr.contains(&0x1b));
    std::fs::remove_dir_all(&home).ok();
}

/// Run `keenable search q -p` against `url` with a pseudo-terminal on
/// stdout (so styling is on) and `TERM` set; returns (stdout, stderr).
#[cfg(unix)]
async fn search_on_a_terminal(url: &str, term: &str) -> (Vec<u8>, Vec<u8>) {
    use std::io::Read;
    use std::os::fd::{FromRawFd, OwnedFd};

    let (mut leader, mut follower) = (0, 0);
    // SAFETY: openpty writes two fresh descriptors into the out-params.
    let rc = unsafe {
        libc::openpty(
            &mut leader,
            &mut follower,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
        )
    };
    assert_eq!(rc, 0, "openpty failed");
    // SAFETY: both are open descriptors this process now owns.
    let (leader, follower) =
        unsafe { (OwnedFd::from_raw_fd(leader), OwnedFd::from_raw_fd(follower)) };
    // Drain the terminal while the command runs, so it never blocks on a
    // full buffer; reading ends with EIO once the last writer closes it.
    let reader = std::thread::spawn(move || {
        let mut file = std::fs::File::from(leader);
        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            match file.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => out.extend_from_slice(&buf[..n]),
            }
        }
        out
    });
    let home = temp_home("term", term);
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_keenable"));
    cmd.args(["search", "q", "-p"])
        .env("KEENABLE_HOME", &home)
        .env("KEENABLE_API_URL", url)
        .env("KEENABLE_API_KEY", KEY)
        .env("TERM", term)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::from(follower))
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    for var in [
        "NO_COLOR",
        "CLICOLOR",
        "CLICOLOR_FORCE",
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
    let child = cmd.spawn().unwrap();
    // The parent's copy of the follower goes with `cmd`, so the reader sees
    // EIO once the child exits.
    drop(cmd);
    let out = tokio::time::timeout(std::time::Duration::from_secs(60), child.wait_with_output())
        .await
        .expect("keenable timed out")
        .unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    let stdout = tokio::task::spawn_blocking(move || reader.join().unwrap())
        .await
        .unwrap();
    std::fs::remove_dir_all(&home).ok();
    (stdout, out.stderr)
}

#[cfg(unix)]
#[tokio::test]
async fn a_terminal_gets_styling_unless_term_is_dumb() {
    let url = search_stub().await;
    // Control: with a real terminal type, styling is on.
    let (stdout, stderr) = search_on_a_terminal(&url, "xterm-256color").await;
    assert!(
        stdout.contains(&0x1b) && stderr.contains(&0x1b),
        "{}",
        text(&stderr)
    );

    let (stdout, stderr) = search_on_a_terminal(&url, "dumb").await;
    assert!(!stdout.contains(&0x1b), "{}", text(&stdout));
    assert!(!stderr.contains(&0x1b), "{}", text(&stderr));
    assert!(text(&stdout).contains("https://stub.example/r"));
}
