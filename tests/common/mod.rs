//! Shared by the integration tests: a loopback stub of the Keenable API
//! that logs what it receives, an isolated `KEENABLE_HOME`, and a throwaway
//! CA for the tests that run the binary through a local TLS-intercepting
//! proxy. Each test crate uses only part of it.
#![allow(dead_code)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair, KeyUsagePurpose};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

/// A throwaway CA (as PEM, for `SSL_CERT_FILE`) and a TLS acceptor serving
/// a leaf certificate it signed.
pub struct Mitm {
    pub ca_pem: String,
    pub acceptor: TlsAcceptor,
}

/// A fresh CA and a leaf certificate for `host`.
pub fn mitm(host: &str) -> Mitm {
    let ca_key = KeyPair::generate().unwrap();
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca_params
        .distinguished_name
        .push(DnType::CommonName, "keenable-cli test MITM CA");
    ca_params.key_usages = vec![
        KeyUsagePurpose::KeyCertSign,
        KeyUsagePurpose::CrlSign,
        KeyUsagePurpose::DigitalSignature,
    ];
    let ca_cert = ca_params.self_signed(&ca_key).unwrap();
    let issuer = Issuer::new(ca_params, ca_key);

    let leaf_key = KeyPair::generate().unwrap();
    let leaf_params = CertificateParams::new(vec![host.to_string()]).unwrap();
    let leaf_cert = leaf_params.signed_by(&leaf_key, &issuer).unwrap();

    let _ = tokio_rustls::rustls::crypto::ring::default_provider().install_default();
    let config = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(
            vec![
                CertificateDer::from(leaf_cert.der().to_vec()),
                CertificateDer::from(ca_cert.der().to_vec()),
            ],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(leaf_key.serialize_der())),
        )
        .unwrap();

    Mitm {
        ca_pem: ca_cert.pem(),
        acceptor: TlsAcceptor::from(Arc::new(config)),
    }
}

/// A new, unique directory under the system temp dir.
pub fn temp_dir(prefix: &str, name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "keenable-{}-{}-{}-{}",
        prefix,
        name,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// One request the stub received: method, path, `X-API-Key`, every header
/// (names lowercased) and the JSON body, if any.
#[derive(Clone, Debug)]
pub struct Seen {
    pub method: String,
    pub path: String,
    pub api_key: Option<String>,
    pub headers: HashMap<String, String>,
    pub body: Option<Value>,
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
    let content_length = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut body = vec![0; content_length];
    stream.read_exact(&mut body).await?;
    let (status, payload) = routes
        .get(path.as_str())
        .cloned()
        .unwrap_or((404, r#"{"error":"Not found"}"#.into()));
    // A 3xx sends the client back to the same path, same origin: a client
    // that follows it shows up as a second request.
    let location = if (300..400).contains(&status) {
        format!("location: {path}\r\n")
    } else {
        String::new()
    };
    seen.lock().unwrap().push(Seen {
        method,
        path,
        api_key: headers.get("x-api-key").cloned(),
        body: serde_json::from_slice(&body).ok(),
        headers,
    });
    let response = format!(
        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\nx-request-id: req_stub\r\n{location}content-length: {}\r\nconnection: close\r\n\r\n{payload}",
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
        format!(r#"{{"last_check":{now},"latest_version":"0.0.0","fetched":true}}"#),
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

/// Run the binary under `home` with `KEENABLE_API_URL` set, `KEENABLE_API_KEY`
/// set to `key_env` (or unset), no proxy or CA variables from the caller's
/// environment, and `extra_env` on top.
pub async fn run_keenable(
    home: &Path,
    api_url: &str,
    args: &[&str],
    key_env: Option<&str>,
    extra_env: &[(&str, &str)],
) -> Output {
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_keenable"));
    cmd.args(args)
        .env("KEENABLE_HOME", home)
        .env("KEENABLE_API_URL", api_url)
        .env("KEENABLE_APP_TITLE", "keenable-cli-test")
        .env("NO_COLOR", "1")
        .stdin(std::process::Stdio::null());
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
    for (name, value) in extra_env {
        cmd.env(name, value);
    }
    tokio::time::timeout(std::time::Duration::from_secs(60), cmd.output())
        .await
        .expect("keenable timed out")
        .unwrap()
}

/// The full key `KEY` is never printed, on either stream.
pub fn assert_key_hidden(out: &Output) {
    for stream in [&out.stdout, &out.stderr] {
        assert!(!text(stream).contains(KEY), "{}", text(stream));
    }
}
