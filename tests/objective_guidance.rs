//! `keenable search --objective`: the flag reaches the request body, and the
//! text agents read (the `--help` of the flag, the README and the shipped
//! skills) carries the standard objective description and passes the flag in
//! every search example. No request leaves the machine.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

/// The description of the `objective` argument of the Keenable search tool,
/// copied unchanged from the tool definitions in keenable-sdk (`TOOL_FILTERS`
/// in rust/src/tools.rs). Do not reword it here: change it there first.
const OBJECTIVE_DESCRIPTION: &str = "Strongly encouraged: always fill this in. Write 2-3 natural sentences, with no field labels and no line breaks, that cover: the facts, figures, dates or names a useful page would state (only ones you actually know; never guess); task context the query does not state (who, where, when, eligibility, date window); which kinds of sources count or must be excluded; what is already established from earlier steps; and what is still unknown. Do not paste the conversation. At most 1,000 characters.";

type Bodies = Arc<Mutex<Vec<Value>>>;

fn repo_file(path: &str) -> String {
    let full = Path::new(env!("CARGO_MANIFEST_DIR")).join(path);
    std::fs::read_to_string(&full).unwrap_or_else(|e| panic!("{}: {e}", full.display()))
}

/// Text with line breaks and runs of spaces collapsed, so a wrapped
/// paragraph still matches.
fn flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

async fn spawn_stub() -> (u16, Bodies) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let bodies = Bodies::default();
    let seen = bodies.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let seen = seen.clone();
            tokio::spawn(async move {
                let _ = serve(stream, seen).await;
            });
        }
    });
    (port, bodies)
}

async fn serve(stream: TcpStream, seen: Bodies) -> std::io::Result<()> {
    let mut stream = BufReader::new(stream);
    let mut line = String::new();
    stream.read_line(&mut line).await?;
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
    seen.lock()
        .unwrap()
        .push(serde_json::from_slice(&body).unwrap_or_default());
    let payload = r#"{"query":"q","results":[],"usage":{"credits_remaining":1}}"#;
    let response = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{payload}",
        payload.len()
    );
    stream.get_mut().write_all(response.as_bytes()).await?;
    stream.get_mut().shutdown().await
}

/// A fresh `KEENABLE_HOME`, under /tmp on Unix (daemon socket path length).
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
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    std::fs::write(
        dir.join(".keenable/.update_check"),
        serde_json::json!({"last_check": now, "latest_version": "0.0.0"}).to_string(),
    )
    .unwrap();
    dir
}

fn command(home: &Path, port: Option<u16>, args: &[&str]) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_keenable"));
    cmd.args(args)
        .env("KEENABLE_HOME", home)
        .env("KEENABLE_APP_TITLE", "keenable-cli-test")
        .env("NO_COLOR", "1")
        .env("NO_PROXY", "127.0.0.1,localhost")
        .env("no_proxy", "127.0.0.1,localhost")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    if let Some(port) = port {
        cmd.env("KEENABLE_API_URL", format!("http://127.0.0.1:{port}"));
    }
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
    cmd
}

#[tokio::test]
async fn objective_reaches_the_search_request_body() {
    let (port, bodies) = spawn_stub().await;
    let home = temp_home("objbody");
    let out = command(
        &home,
        Some(port),
        &[
            "search",
            "rust async",
            "--json",
            "--objective",
            "Find the tokio docs page on spawn_blocking.",
        ],
    )
    .output()
    .await
    .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let seen = bodies.lock().unwrap();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(seen[0]["query"], "rust async");
    assert_eq!(
        seen[0]["objective"],
        "Find the tokio docs page on spawn_blocking."
    );
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn the_objective_flag_help_is_the_standard_description() {
    let home = temp_home("objhelp");
    let out = command(&home, None, &["search", "--help"])
        .output()
        .await
        .unwrap();
    assert!(out.status.success());
    let help = flat(&String::from_utf8_lossy(&out.stdout));
    assert!(
        // clap drops the final period of a doc comment.
        help.contains(flat(OBJECTIVE_DESCRIPTION).trim_end_matches('.')),
        "search --help does not carry the objective description"
    );
    std::fs::remove_dir_all(&home).ok();
}

#[test]
fn readme_and_skills_carry_the_standard_description() {
    for path in [
        "README.md",
        "skills/keenable/SKILL.md",
        "skills/keenable-search/SKILL.md",
        "skills/keenable-research/SKILL.md",
    ] {
        assert!(
            flat(&repo_file(path)).contains(&flat(OBJECTIVE_DESCRIPTION)),
            "{path} does not carry the objective description"
        );
    }
}

/// Every `keenable search` command in a skill passes `--objective`: agents
/// copy the examples they read.
#[test]
fn every_skill_search_example_passes_an_objective() {
    for path in [
        "skills/keenable/SKILL.md",
        "skills/keenable-search/SKILL.md",
        "skills/keenable-research/SKILL.md",
        "skills/keenable-docs-lookup/SKILL.md",
    ] {
        let mut in_fence = false;
        for line in repo_file(path).lines() {
            if line.starts_with("```") {
                in_fence = !in_fence;
            } else if in_fence && line.starts_with("keenable search ") && !line.contains("<QUERY>")
            {
                assert!(
                    line.contains("--objective"),
                    "{path}: search example without --objective: {line}"
                );
            }
        }
    }
}
