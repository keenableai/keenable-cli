use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Serialize, Deserialize, Debug, Default, Clone)]
pub struct DaemonRequest {
    pub command: String,
    /// Search: the POST /v1/search body. Fetch: the POST /v1/fetch body;
    /// keyless fetch posts to /v1/fetch/public.
    #[serde(default)]
    pub body: Option<Value>,
    /// Keyless fetch (POST /v1/fetch/public).
    #[serde(default)]
    pub keyless: bool,
    /// Fetch only: groups the call with related searches and fetches.
    #[serde(default)]
    pub session_id: Option<String>,
    /// `--timeout`: seconds the daemon gives this request, response body
    /// included. None (a client from before `--timeout`): the daemon
    /// client's own `api::CLIENT_TIMEOUT` (60s).
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    /// The client's resolved API base URL. Filled in by `daemon_request`;
    /// a daemon started against another base refuses the request.
    #[serde(default)]
    pub api_base: Option<String>,
    /// The client's CLI version and build (see `DaemonIdentity`). Filled in
    /// by `daemon_request`; a daemon from another build refuses the request,
    /// since it would silently drop request fields it doesn't know (serde
    /// skips unknown fields).
    #[serde(default)]
    pub cli_version: Option<String>,
    #[serde(default)]
    pub build: Option<String>,
    /// The client's `net::env_fingerprint()`. The daemon captured its proxy
    /// and CA settings when it was spawned; on a mismatch it exits so the
    /// next command spawns one with the current settings.
    #[serde(default)]
    #[cfg_attr(not(unix), allow(dead_code))] // read only by the Unix daemon
    pub net_env: Option<String>,
}

pub const SESSION_ID_HEADER: &str = "X-Keenable-Session-Id";

impl DaemonRequest {
    /// `request` with this request's `--timeout`, when one was given.
    pub fn with_timeout(&self, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match self.timeout_secs {
            Some(secs) => request.timeout(std::time::Duration::from_secs(secs)),
            None => request,
        }
    }

    /// How long the client waits for the daemon's answer: longer than the
    /// request's own timeout, so a slow upstream yields the daemon's
    /// structured error instead of a client timeout.
    #[cfg_attr(not(unix), allow(dead_code))]
    pub fn answer_wait(&self) -> std::time::Duration {
        let request = self
            .timeout_secs
            .map_or(crate::api::CLIENT_TIMEOUT, std::time::Duration::from_secs);
        request + std::time::Duration::from_secs(15)
    }

    /// The fetch call on `base`, shared by the daemon and the direct HTTP
    /// path: POST /v1/fetch with `body` (/v1/fetch/public without a key).
    /// None when `body` is missing.
    pub fn fetch_request(
        &self,
        client: &reqwest::Client,
        base: &str,
        authenticated: bool,
    ) -> Option<reqwest::RequestBuilder> {
        let path = if authenticated {
            "/v1/fetch"
        } else {
            "/v1/fetch/public"
        };
        let request = client
            .post(crate::api::api_url_at(base, path))
            .json(self.body.as_ref()?);
        let request = match &self.session_id {
            Some(id) => request.header(SESSION_ID_HEADER, id),
            None => request,
        };
        Some(self.with_timeout(request))
    }
}

#[derive(Serialize, Deserialize, Debug)]
pub struct DaemonResponse {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// File stem for the daemon serving `base`: `daemon` for the production API
/// (the historical `daemon.sock` / `daemon.pid`), `daemon-<hash>` for an
/// override, so switching `KEENABLE_API_URL` never stops another base's
/// daemon. The 12-hex-digit FNV-1a hash is stable across builds and keeps the
/// socket path short (macOS caps it at 104 bytes).
#[cfg_attr(not(unix), allow(dead_code))]
fn daemon_stem(base: &str) -> String {
    if base == crate::constants::DEFAULT_API_BASE_URL {
        return "daemon".to_string();
    }
    let hash = base.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    format!("daemon-{:012x}", hash >> 16)
}

/// What a daemon must share with a client to serve it: the API base it
/// calls, the CLI version, and the exact build (so two source builds of the
/// same version still differ). Clients tag requests with theirs, the daemon
/// tags every response with its own, and any difference — including a
/// daemon too old to report all three — gets the daemon replaced.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(unix), allow(dead_code))]
pub struct DaemonIdentity {
    pub api_base: String,
    pub cli_version: String,
    pub build: String,
}

#[cfg_attr(not(unix), allow(dead_code))]
impl DaemonIdentity {
    /// This process's identity. The build part is read once per process: a
    /// daemon keeps reporting the binary it started from even after an
    /// upgrade replaces the file on disk, which is exactly the mismatch the
    /// next (new) client must see.
    pub fn current() -> Self {
        static BUILD: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        let build = BUILD.get_or_init(|| {
            std::env::current_exe()
                .map(|exe| build_id_of(&exe))
                .unwrap_or_else(|_| "unknown".to_string())
        });
        DaemonIdentity {
            api_base: crate::api::api_base().to_string(),
            cli_version: env!("CARGO_PKG_VERSION").to_string(),
            build: build.clone(),
        }
    }

    /// Add this identity to a serialized request or response.
    fn tag(&self, value: &mut Value) {
        value["api_base"] = Value::String(self.api_base.clone());
        value["cli_version"] = Value::String(self.cli_version.clone());
        value["build"] = Value::String(self.build.clone());
    }

    /// The identity a daemon reported; None when any part is missing.
    fn from_tagged(value: &Value) -> Option<Self> {
        Some(DaemonIdentity {
            api_base: value["api_base"].as_str()?.to_string(),
            cli_version: value["cli_version"].as_str()?.to_string(),
            build: value["build"].as_str()?.to_string(),
        })
    }

    /// Daemon side: whether to refuse a request. The base follows
    /// `refuses_base`; a version or build that is present and differs is
    /// refused. Clients that predate those tags are older than this daemon,
    /// which understands all their fields, so they are served.
    fn refuses(&self, req: &DaemonRequest) -> bool {
        let differs =
            |theirs: &Option<String>, ours: &str| theirs.as_deref().is_some_and(|t| t != ours);
        refuses_base(req.api_base.as_deref(), &self.api_base)
            || differs(&req.cli_version, &self.cli_version)
            || differs(&req.build, &self.build)
    }
}

/// Size and modification time of the executable: changes on every rebuild
/// or reinstall without needing a build script.
#[cfg_attr(not(unix), allow(dead_code))]
fn build_id_of(exe: &std::path::Path) -> String {
    match std::fs::metadata(exe) {
        Ok(meta) => {
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos());
            format!("{}-{}", meta.len(), mtime)
        }
        Err(_) => "unknown".to_string(),
    }
}

/// Daemon side: whether a daemon serving `daemon_base` must refuse a request
/// tagged with `req_base`. Untagged requests come from CLIs older than the
/// tag, which only know the default base — serve them only if that's ours.
#[cfg_attr(not(unix), allow(dead_code))]
fn refuses_base(req_base: Option<&str>, daemon_base: &str) -> bool {
    match req_base {
        Some(base) => base != daemon_base,
        None => daemon_base != crate::constants::DEFAULT_API_BASE_URL,
    }
}

/// What `keenable doctor` sees of this API base's daemon. Probing starts,
/// stops and cleans up nothing. Windows only ever builds `Unsupported`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(unix), allow(dead_code))]
pub enum DaemonProbe {
    /// No daemon is used here (Windows, or a socket path over the OS limit).
    Unsupported(&'static str),
    NotRunning,
    /// A socket file is left over, but nothing accepts connections on it.
    /// The next search or fetch cleans it up.
    StaleSocket,
    /// A daemon accepted the connection but did not answer the handshake.
    Unresponsive {
        pid: Option<u32>,
    },
    /// Running; `identity` is what it reported (None: too old to report it).
    Running {
        pid: Option<u32>,
        identity: Option<DaemonIdentity>,
    },
}

impl DaemonProbe {
    /// Classify a handshake answer: `answer` is the daemon's reply line,
    /// None when it never answered. Only a daemon response (an object with
    /// a boolean `ok`, tagged or, from an older daemon, not) counts as
    /// running. Pure for unit tests.
    #[cfg_attr(not(unix), allow(dead_code))]
    fn from_answer(answer: Option<&str>, pid: Option<u32>) -> Self {
        let response = answer
            .and_then(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|value| value["ok"].is_boolean());
        match response {
            Some(value) => DaemonProbe::Running {
                pid,
                identity: DaemonIdentity::from_tagged(&value),
            },
            None => DaemonProbe::Unresponsive { pid },
        }
    }
}

/// A daemon round-trip failed.
pub enum DaemonError {
    /// The request never reached the daemon (no daemon, another identity, a
    /// failed handshake, a daemon stepping aside): the same attempt may go
    /// direct.
    Unavailable,
    /// The request was handed to the daemon but no answer came back: it may
    /// have reached the API, so it is a failed attempt for `--retries`.
    #[cfg_attr(not(unix), allow(dead_code))]
    Lost,
}

// ── Unix implementation (Unix sockets) ──────────────────────────────────────

#[cfg(unix)]
mod platform {
    use super::*;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;
    use tokio::sync::{Mutex, Notify};
    use tokio::time::Instant;

    use crate::api::{ApiError, api_base, api_key_client, bare_client, handle_response};
    use crate::config;
    use crate::net;

    const IDLE_TIMEOUT: Duration = Duration::from_secs(300); // 5 minutes
    /// The longest a request may take (`--timeout` of 3600s) plus slack:
    /// a daemon stepping aside lets accepted requests finish within their
    /// own deadlines.
    const DRAIN_TIMEOUT: Duration = Duration::from_secs(3600 + 15);

    /// Command a client sends first on each connection. A current daemon answers
    /// with its tagged identity and does nothing else; an older daemon answers
    /// "Unknown command" without a tag, which the client treats as a mismatch —
    /// so the real request never reaches an incompatible daemon.
    const HANDSHAKE_COMMAND: &str = "identity";

    /// Error string for a request from a client with a different identity.
    const IDENTITY_MISMATCH: &str = "Daemon API base, CLI version or build mismatch";

    /// sun_path size, including the trailing NUL.
    const MAX_SOCKET_PATH: usize = if cfg!(target_os = "macos") { 104 } else { 108 };

    /// Whether this base's socket path is too long to bind: commands go
    /// direct then.
    fn socket_path_too_long() -> bool {
        socket_path().as_os_str().len() >= MAX_SOCKET_PATH
    }

    /// Serialize a response as one protocol line, tagged with the daemon's
    /// identity so clients can tell who served it. Older daemons omit the
    /// tag, which clients treat as a mismatch.
    fn response_line(resp: &DaemonResponse, identity: &DaemonIdentity) -> String {
        let mut value = serde_json::to_value(resp).unwrap_or_default();
        identity.tag(&mut value);
        let mut line = serde_json::to_string(&value).unwrap_or_default();
        line.push('\n');
        line
    }

    fn daemon_dir() -> PathBuf {
        config::require_home_dir().join(".keenable")
    }

    /// Socket of the daemon for this process's API base.
    fn socket_path() -> PathBuf {
        daemon_dir().join(format!("{}.sock", daemon_stem(api_base())))
    }

    fn pid_path() -> PathBuf {
        daemon_dir().join(format!("{}.pid", daemon_stem(api_base())))
    }

    /// Most a single connection may send: far above any real request (a
    /// query and its filters), far below anything that strains memory.
    const MAX_CONNECTION_INPUT: u64 = 1024 * 1024;

    /// Whether a connecting peer runs as the daemon's own user. Unknown on
    /// either side means the platform couldn't say; the socket's 0600 mode
    /// is then the only gate, as before.
    fn same_user(peer_uid: Option<u32>, own_uid: Option<u32>) -> bool {
        match (peer_uid, own_uid) {
            (Some(peer), Some(own)) => peer == own,
            _ => true,
        }
    }

    pub async fn run_daemon() {
        let api_key = config::get_api_key();
        let authenticated = api_key.is_some();
        // First thing: pin this binary's build before anything can replace it.
        let identity = Arc::new(DaemonIdentity::current());

        let sock = socket_path();

        // Clean up stale socket — but two commands racing can both spawn a
        // daemon, and the loser must not unlink the winner's live socket.
        if sock.exists() {
            if std::os::unix::net::UnixStream::connect(&sock).is_ok() {
                return; // another daemon is already serving
            }
            fs::remove_file(&sock).ok();
        }

        // Ensure parent dir exists; it holds credentials and the daemon
        // socket, so keep it private to the user.
        config::ensure_private_config_dir().ok();

        let listener = match UnixListener::bind(&sock) {
            Ok(l) => l,
            // Lost the spawn race to another daemon — exit quietly.
            Err(_) if std::os::unix::net::UnixStream::connect(&sock).is_ok() => return,
            Err(e) => {
                eprintln!("Failed to bind daemon socket: {}", e);
                std::process::exit(1);
            }
        };

        // Anyone who can write to the socket can use the stored API key —
        // don't rely on umask.
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&sock, fs::Permissions::from_mode(0o600)).ok();
        }

        // Only this user's processes may use the daemon (and with it the
        // stored API key). The file mode already says so; the peer check
        // also covers a socket whose mode could not be set.
        let own_uid = {
            use std::os::unix::fs::MetadataExt;
            fs::metadata(&sock).map(|m| m.uid()).ok()
        };

        // Write PID file
        config::atomic_write(&pid_path(), &std::process::id().to_string(), true).ok();

        let client = match &api_key {
            Some(key) => api_key_client(key),
            None => bare_client(),
        };
        // Clients validate SSL_CERT_FILE before using the daemon, so this
        // only trips if the file broke in between; they fall back to direct.
        let client = match client {
            Ok(c) => Arc::new(c),
            Err(e) => {
                crate::ui::error(&format!("Invalid SSL_CERT_FILE: {}", e));
                crate::ui::hint(net::CERT_FILE_HINT);
                remove_own_files();
                std::process::exit(1);
            }
        };
        let own_env = Arc::new(net::env_fingerprint());
        // Requests being served right now, and the signal that a caller with
        // different network settings asked us to step aside.
        let in_flight = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(Notify::new());
        let authenticated = Arc::new(authenticated);
        let last_activity = Arc::new(Mutex::new(Instant::now()));

        // Spawn idle timeout watcher
        let last_activity_clone = last_activity.clone();
        let sock_clone = sock.clone();
        let in_flight_clone = in_flight.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(30)).await;
                let elapsed = last_activity_clone.lock().await.elapsed();
                // Idle means no request in flight: a long `--timeout`
                // request keeps the daemon up until it is answered.
                if elapsed >= IDLE_TIMEOUT && in_flight_clone.load(Ordering::SeqCst) == 0 {
                    // Clean up only if the files are still ours — a newer
                    // daemon may have replaced them.
                    let owns_files = fs::read_to_string(pid_path())
                        .map(|p| p.trim() == std::process::id().to_string())
                        .unwrap_or(false);
                    if owns_files {
                        fs::remove_file(&sock_clone).ok();
                        fs::remove_file(pid_path()).ok();
                    }
                    // A client may have connected between the idle check and
                    // the unlink; exiting now would EOF its in-flight request.
                    // The socket is gone, so no new connections can race in —
                    // re-check and keep serving the straggler if one arrived.
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    if last_activity_clone.lock().await.elapsed() >= IDLE_TIMEOUT
                        && in_flight_clone.load(Ordering::SeqCst) == 0
                    {
                        std::process::exit(0);
                    }
                }
            }
        });

        loop {
            let accepted = tokio::select! {
                accepted = listener.accept() => accepted,
                _ = stop.notified() => break,
            };
            match accepted {
                Ok((stream, _)) => {
                    if !same_user(stream.peer_cred().ok().map(|c| c.uid()), own_uid) {
                        continue;
                    }
                    *last_activity.lock().await = Instant::now();
                    let client = client.clone();
                    let authenticated = authenticated.clone();
                    let identity = identity.clone();
                    let last_activity = last_activity.clone();
                    let own_env = own_env.clone();
                    let in_flight = in_flight.clone();
                    let stop = stop.clone();
                    tokio::spawn(async move {
                        let (reader, mut writer) = stream.into_split();
                        // A connection carries a handshake and one request;
                        // cap what it may send so a runaway peer can't make
                        // the daemon buffer without bound.
                        let mut lines = BufReader::new(reader.take(MAX_CONNECTION_INPUT)).lines();

                        while let Ok(Some(line)) = lines.next_line().await {
                            *last_activity.lock().await = Instant::now();

                            let response = match serde_json::from_str::<DaemonRequest>(&line) {
                                // Reply first, then exit — login/logout use this
                                // to restart the daemon with new auth state.
                                Ok(req) if req.command == "shutdown" => {
                                    let resp = DaemonResponse {
                                        ok: true,
                                        data: None,
                                        error: None,
                                    };
                                    reply_and_exit(&mut writer, &resp, &identity).await;
                                }
                                // Handshake: the tag added below is the answer.
                                Ok(req) if req.command == HANDSHAKE_COMMAND => DaemonResponse {
                                    ok: true,
                                    data: None,
                                    error: None,
                                },
                                Ok(req) if identity.refuses(&req) => {
                                    err_response(IDENTITY_MISMATCH)
                                }
                                // Proxy/CA env changed since this daemon was
                                // spawned: its client is stale. The caller
                                // goes direct; the next command respawns us.
                                // Other connections' requests still finish.
                                Ok(req)
                                    if req
                                        .net_env
                                        .as_ref()
                                        .is_some_and(|fp| fp != own_env.as_str()) =>
                                {
                                    DaemonResponse {
                                        ok: false,
                                        data: Some(serde_json::json!({ "restart": true })),
                                        error: Some("Network settings changed".into()),
                                    }
                                }
                                Ok(req) => {
                                    in_flight.fetch_add(1, Ordering::SeqCst);
                                    let resp = handle_request(
                                        &client,
                                        &identity.api_base,
                                        *authenticated,
                                        req,
                                    )
                                    .await;
                                    let resp_line = response_line(&resp, &identity);
                                    let written = writer.write_all(resp_line.as_bytes()).await;
                                    *last_activity.lock().await = Instant::now();
                                    in_flight.fetch_sub(1, Ordering::SeqCst);
                                    if written.is_err() {
                                        break;
                                    }
                                    continue;
                                }
                                Err(e) => DaemonResponse {
                                    ok: false,
                                    data: None,
                                    error: Some(format!("Invalid request: {}", e)),
                                },
                            };

                            let restart =
                                response.data.as_ref().is_some_and(|d| d["restart"] == true);
                            let resp_line = response_line(&response, &identity);
                            let written = writer.write_all(resp_line.as_bytes()).await;
                            if restart {
                                stop.notify_one();
                                break;
                            }
                            if written.is_err() {
                                break;
                            }
                        }
                    });
                }
                Err(e) => {
                    eprintln!("Daemon accept error: {}", e);
                }
            }
        }

        // Stepping aside for a caller with different network settings: stop
        // accepting and give up the socket so the next command spawns a
        // fresh daemon, then let requests already in flight finish (bounded
        // by the longest request timeout plus slack) before exiting.
        drop(listener);
        remove_own_files();
        let deadline = Instant::now() + DRAIN_TIMEOUT;
        // A connection accepted just before the stop may not have read its
        // request yet; give it a moment to register.
        tokio::time::sleep(Duration::from_millis(200)).await;
        while in_flight.load(Ordering::SeqCst) > 0 && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        std::process::exit(0);
    }

    /// Remove the socket and PID file, but only while the PID file still
    /// names this process — a newer daemon may already have replaced them.
    fn remove_own_files() {
        let owns_files = fs::read_to_string(pid_path())
            .map(|p| p.trim() == std::process::id().to_string())
            .unwrap_or(false);
        if owns_files {
            fs::remove_file(socket_path()).ok();
            fs::remove_file(pid_path()).ok();
        }
    }

    async fn reply_and_exit(
        writer: &mut tokio::net::unix::OwnedWriteHalf,
        resp: &DaemonResponse,
        identity: &DaemonIdentity,
    ) -> ! {
        let resp_line = response_line(resp, identity);
        let _ = writer.write_all(resp_line.as_bytes()).await;
        remove_own_files();
        std::process::exit(0);
    }

    /// Send an API request and convert the result into a DaemonResponse.
    /// Errors carry `authenticated` (whether this daemon sent a key), so the
    /// client's hint matches the request rather than the current config.
    async fn send_api(request: reqwest::RequestBuilder, authenticated: bool) -> DaemonResponse {
        match request.send().await {
            Ok(r) => match handle_response(r).await {
                Ok(data) => DaemonResponse {
                    ok: true,
                    data: Some(data),
                    error: None,
                },
                Err(api_err) => api_error_response(&api_err, authenticated),
            },
            Err(e) => api_error_response(&ApiError::from_transport(&e), authenticated),
        }
    }

    /// Forward the structured error so the client can reconstruct ApiError,
    /// plus `status` and whether this daemon sent the request with a key.
    /// Transport failures also carry `transport` / `timeout` (the client
    /// retries those directly) and their `hint`.
    pub(crate) fn api_error_response(api_err: &ApiError, authenticated: bool) -> DaemonResponse {
        let mut data = api_err.to_yaml_value();
        data["status"] = serde_json::json!(api_err.status);
        data["authenticated"] = serde_json::json!(authenticated);
        if let Some(hint) = &api_err.transport_hint {
            data["hint"] = serde_json::json!(hint);
        }
        if let Some(url) = &api_err.server_billing_url {
            data["billing_url"] = serde_json::json!(url);
        }
        if let Some(flag) = api_err.retryable {
            data["retryable"] = serde_json::json!(flag);
        }
        if api_err.transport {
            data["transport"] = serde_json::json!(true);
            data["timeout"] = serde_json::json!(api_err.timeout);
        }
        DaemonResponse {
            ok: false,
            data: Some(data),
            error: Some(api_err.display()),
        }
    }

    fn err_response(msg: &str) -> DaemonResponse {
        DaemonResponse {
            ok: false,
            data: None,
            error: Some(msg.to_string()),
        }
    }

    fn endpoint(base: &str, path: &str, authenticated: bool) -> String {
        if authenticated {
            format!("{base}{path}")
        } else {
            format!("{base}{path}/public")
        }
    }

    async fn handle_request(
        client: &reqwest::Client,
        base: &str,
        authenticated: bool,
        req: DaemonRequest,
    ) -> DaemonResponse {
        match req.command.as_str() {
            "search" => {
                let body = match &req.body {
                    Some(b) => b.clone(),
                    None => return err_response("Missing body"),
                };
                send_api(
                    req.with_timeout(
                        client
                            .post(endpoint(base, "/v1/search", authenticated))
                            .json(&body),
                    ),
                    authenticated,
                )
                .await
            }
            "fetch" => match req.fetch_request(client, base, authenticated) {
                Some(request) => send_api(request, authenticated).await,
                None => err_response("Missing urls"),
            },
            "ping" => DaemonResponse {
                ok: true,
                data: None,
                error: None,
            },
            _ => err_response(&format!("Unknown command: {}", req.command)),
        }
    }

    // ── Client side: connect to daemon ──────────────────────────────────────

    /// Stop every running daemon (one per API base) and clean up their
    /// files. Called after login/logout so daemons restart with the new auth
    /// state.
    pub fn kill_daemon() {
        let Ok(entries) = fs::read_dir(daemon_dir()) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(stem) = name.strip_suffix(".sock")
                && stem.starts_with("daemon")
            {
                stop_daemon(&entry.path(), &daemon_dir().join(format!("{stem}.pid")));
            }
        }
    }

    /// Ask the daemon at `sock` to shut down, then remove its files — but
    /// only if they still belong to it. A replacement started concurrently
    /// (by another command) rewrites the pid file; its files must survive.
    fn stop_daemon(sock: &Path, pid: &Path) {
        use std::io::{BufRead, Write};
        let before = fs::read_to_string(pid).ok();
        // Ask over the socket rather than signaling the pid file's process —
        // a stale pid may have been recycled by an unrelated process.
        if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(sock) {
            stream.set_write_timeout(Some(Duration::from_secs(2))).ok();
            stream.set_read_timeout(Some(Duration::from_secs(2))).ok();
            if stream.write_all(b"{\"command\":\"shutdown\"}\n").is_ok() {
                // Wait for the ack so the exit (and file cleanup) lands before
                // we remove/recreate the files ourselves.
                let mut line = String::new();
                std::io::BufReader::new(&stream).read_line(&mut line).ok();
            }
        }
        // A pre-shutdown-command daemon answers "Unknown command" and stays
        // up; removing its files orphans it until its idle exit, while new
        // commands spawn a fresh daemon. A current daemon removed its own
        // files already, so the pid file no longer matches and we skip this.
        if fs::read_to_string(pid).ok() == before {
            fs::remove_file(sock).ok();
            fs::remove_file(pid).ok();
        }
    }

    pub fn is_daemon_running() -> bool {
        let sock = socket_path();
        if !sock.exists() {
            return false;
        }
        // Try to connect to verify it's alive
        let pid = pid_path();
        let before = fs::read_to_string(&pid).ok();
        match std::os::unix::net::UnixStream::connect(&sock) {
            Ok(_) => true,
            Err(_) => {
                // Stale socket, clean up — unless a daemon started meanwhile
                // (it rewrites the pid file); its files must survive.
                if fs::read_to_string(&pid).ok() == before {
                    fs::remove_file(&sock).ok();
                    fs::remove_file(&pid).ok();
                }
                false
            }
        }
    }

    /// Look at this base's daemon without changing anything: unlike
    /// `is_daemon_running`, a stale socket file is reported, not removed.
    /// A live daemon is asked for its identity (the handshake every
    /// request starts with), which counts as activity for its idle timer.
    pub fn probe_daemon() -> DaemonProbe {
        if socket_path_too_long() {
            return DaemonProbe::Unsupported("its socket path is too long, so commands go direct");
        }
        let sock = socket_path();
        if !sock.exists() {
            return DaemonProbe::NotRunning;
        }
        let pid = fs::read_to_string(pid_path())
            .ok()
            .and_then(|p| p.trim().parse().ok());
        // One deadline for connect, write and read: a wedged daemon (a full
        // listen queue blocks connect) is unresponsive, not a hang.
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || tx.send(handshake(&sock)).ok());
        match rx.recv_timeout(PROBE_DEADLINE) {
            Ok(Err(())) => DaemonProbe::StaleSocket,
            Ok(Ok(answer)) => DaemonProbe::from_answer(answer.as_deref(), pid),
            Err(_) => DaemonProbe::Unresponsive { pid },
        }
    }

    /// How long `probe_daemon` waits for the whole handshake.
    const PROBE_DEADLINE: Duration = Duration::from_secs(2);

    /// The longest identity answer `probe_daemon` reads.
    const MAX_PROBE_ANSWER: u64 = 64 * 1024;

    /// Send the `identity` handshake on `sock`: Err when nothing accepts the
    /// connection, else the answer line (None without one).
    fn handshake(sock: &std::path::Path) -> Result<Option<String>, ()> {
        use std::io::{BufRead, Read, Write};
        let mut stream = std::os::unix::net::UnixStream::connect(sock).map_err(drop)?;
        stream.set_write_timeout(Some(PROBE_DEADLINE)).ok();
        stream.set_read_timeout(Some(PROBE_DEADLINE)).ok();
        let request = serde_json::json!({ "command": HANDSHAKE_COMMAND }).to_string() + "\n";
        if stream.write_all(request.as_bytes()).is_err() {
            return Ok(None);
        }
        let mut line = String::new();
        let read = std::io::BufReader::new((&stream).take(MAX_PROBE_ANSWER)).read_line(&mut line);
        // A line cut off at the cap has no newline: not an answer.
        Ok((read.is_ok_and(|n| n > 0) && line.ends_with('\n')).then_some(line))
    }

    pub fn start_daemon() -> Result<(), String> {
        let exe = std::env::current_exe().map_err(|e| format!("Cannot find executable: {}", e))?;

        let child = std::process::Command::new(exe)
            .arg("daemon")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| format!("Failed to start daemon: {}", e))?;

        // Detach — we don't wait on the child
        drop(child);

        // Wait for daemon to accept connections (up to 3s)
        let sock = socket_path();
        for _ in 0..30 {
            if sock.exists() && std::os::unix::net::UnixStream::connect(&sock).is_ok() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Err("Daemon did not start in time".to_string())
    }

    pub fn ensure_daemon() -> Result<(), String> {
        // bind() would fail on an over-long path; go direct right away
        // instead of waiting for a daemon that can never start.
        if socket_path_too_long() {
            return Err("Daemon socket path is too long".to_string());
        }
        if !is_daemon_running() {
            start_daemon()?;
        }
        Ok(())
    }

    /// Send a request to the daemon. A daemon with a different identity —
    /// another API base, left running by another CLI version or build after
    /// an upgrade, or too old to report one — is detected by the handshake
    /// before the request is sent, and replaced once. If the mismatch
    /// persists (e.g. a concurrent command won the restart) the caller goes
    /// direct.
    pub async fn daemon_request(req: &DaemonRequest) -> Result<DaemonResponse, DaemonError> {
        let identity = DaemonIdentity::current();
        let tagged_line = |value: &mut Value| {
            identity.tag(value);
            let mut line = serde_json::to_string(value).map_err(|_| DaemonError::Unavailable)?;
            line.push('\n');
            Ok::<_, DaemonError>(line)
        };
        let handshake = tagged_line(&mut serde_json::json!({ "command": HANDSHAKE_COMMAND }))?;
        // Stamp every request with this process's network env, so a daemon
        // spawned under different proxy/CA settings steps aside.
        let mut payload = serde_json::to_value(req).map_err(|_| DaemonError::Unavailable)?;
        payload["net_env"] = serde_json::json!(net::env_fingerprint());
        let request = tagged_line(&mut payload)?;

        for attempt in 0..2 {
            if let Some(resp) = exchange(&handshake, &request, &identity, req.answer_wait()).await?
            {
                return Ok(resp);
            }
            if attempt == 0 {
                stop_daemon(&socket_path(), &pid_path());
                start_daemon().map_err(|_| DaemonError::Unavailable)?;
            }
        }
        Err(DaemonError::Unavailable)
    }

    /// Handshake, then the request, on one connection. Ok(None) means the
    /// daemon has another identity (or predates the tag): checked on the
    /// handshake so the request is never sent, and again on the response as
    /// a backstop.
    async fn exchange(
        handshake: &str,
        request: &str,
        identity: &DaemonIdentity,
        answer_wait: Duration,
    ) -> Result<Option<DaemonResponse>, DaemonError> {
        let stream = tokio::net::UnixStream::connect(socket_path())
            .await
            .map_err(|_| DaemonError::Unavailable)?;
        let (reader, mut writer) = stream.into_split();
        let mut lines = BufReader::new(reader).lines();

        writer
            .write_all(handshake.as_bytes())
            .await
            .map_err(|_| DaemonError::Unavailable)?;
        let hello = read_value(&mut lines, Duration::from_secs(5)).await?;
        if DaemonIdentity::from_tagged(&hello).as_ref() != Some(identity) {
            return Ok(None);
        }

        writer
            .write_all(request.as_bytes())
            .await
            .map_err(|_| DaemonError::Unavailable)?;
        // Wait longer than the request's own timeout (`answer_wait`), so a
        // slow upstream yields the daemon's structured error instead of a
        // client timeout that falls back to a second, equally slow direct
        // request.
        let value = read_value(&mut lines, answer_wait)
            .await
            .map_err(|_| DaemonError::Lost)?;
        if DaemonIdentity::from_tagged(&value).as_ref() != Some(identity) {
            return Ok(None);
        }
        let resp: DaemonResponse = serde_json::from_value(value).map_err(|_| DaemonError::Lost)?;
        // The daemon is stepping aside: its network settings were stale.
        if resp.data.as_ref().is_some_and(|d| d["restart"] == true) {
            return Err(DaemonError::Unavailable);
        }
        Ok(Some(resp))
    }

    async fn read_value(
        lines: &mut tokio::io::Lines<BufReader<tokio::net::unix::OwnedReadHalf>>,
        timeout: Duration,
    ) -> Result<Value, DaemonError> {
        match tokio::time::timeout(timeout, lines.next_line()).await {
            Ok(Ok(Some(line))) => serde_json::from_str(&line).map_err(|_| DaemonError::Unavailable),
            _ => Err(DaemonError::Unavailable),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn only_the_daemons_own_user_may_connect() {
            assert!(same_user(Some(501), Some(501)));
            assert!(!same_user(Some(0), Some(501)));
            assert!(!same_user(Some(502), Some(501)));
            assert!(same_user(None, Some(501)));
            assert!(same_user(Some(501), None));
        }
        use crate::api::ApiError;

        fn forbidden() -> ApiError {
            ApiError {
                status: 403,
                error: "Forbidden".into(),
                message: Some("no".into()),
                request_id: Some("req-1".into()),
                ..Default::default()
            }
        }

        #[test]
        fn forwarded_error_carries_the_daemons_auth_state() {
            for authenticated in [true, false] {
                let resp = api_error_response(&forbidden(), authenticated);
                assert!(!resp.ok);
                let data = resp.data.expect("structured error data");
                assert_eq!(data["authenticated"], serde_json::json!(authenticated));
                assert_eq!(data["status"], 403);
                assert_eq!(data["error"], "Forbidden");
                assert_eq!(data["request_id"], "req-1");
                assert_eq!(resp.error.as_deref(), Some("Forbidden: no"));
            }
        }
    }
}

/// Whether the socket/PID files still belong to the daemon `kill_daemon`
/// stopped: the PID file is unchanged since before the shutdown request.
#[cfg_attr(not(unix), allow(dead_code))]
// ── Windows stubs (no daemon support) ───────────────────────────────────────
#[cfg(not(unix))]
mod platform {
    use super::*;

    pub async fn run_daemon() {
        eprintln!("Daemon is not supported on Windows");
        std::process::exit(1);
    }

    pub fn kill_daemon() {}

    pub fn probe_daemon() -> DaemonProbe {
        DaemonProbe::Unsupported("the background daemon is not used on Windows")
    }

    pub fn ensure_daemon() -> Result<(), String> {
        Err("Daemon is not supported on Windows".to_string())
    }

    pub async fn daemon_request(_req: &DaemonRequest) -> Result<DaemonResponse, DaemonError> {
        Err(DaemonError::Unavailable)
    }
}

// Re-export platform functions at module level
pub use platform::*;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::constants::DEFAULT_API_BASE_URL;

    #[test]
    fn default_base_keeps_the_historical_daemon_files() {
        assert_eq!(daemon_stem(DEFAULT_API_BASE_URL), "daemon");
    }

    #[test]
    fn override_bases_get_their_own_stable_short_stem() {
        let a = daemon_stem("http://127.0.0.1:8080");
        let b = daemon_stem("http://127.0.0.1:8081");
        assert_ne!(a, b);
        assert_ne!(a, "daemon");
        // Stable: the same base always maps to the same file (FNV-1a 64,
        // cross-checked in Python).
        assert_eq!(a, daemon_stem("http://127.0.0.1:8080"));
        assert_eq!(daemon_stem("http://127.0.0.1:8080"), "daemon-75327da3b04b");
        // Short: "daemon-" + 12 hex digits, whatever the base length.
        let long = daemon_stem(&format!("https://{}.example/prefix", "x".repeat(200)));
        assert_eq!(long.len(), 19);
        assert!(long[7..].chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn tagged_requests_must_match_the_daemon_base() {
        let local = "http://127.0.0.1:8080";
        assert!(!refuses_base(
            Some(DEFAULT_API_BASE_URL),
            DEFAULT_API_BASE_URL
        ));
        assert!(!refuses_base(Some(local), local));
        assert!(refuses_base(Some(local), DEFAULT_API_BASE_URL));
        assert!(refuses_base(Some(DEFAULT_API_BASE_URL), local));
    }

    fn identity(base: &str, version: &str, build: &str) -> DaemonIdentity {
        DaemonIdentity {
            api_base: base.into(),
            cli_version: version.into(),
            build: build.into(),
        }
    }

    #[test]
    fn identity_tag_round_trips_through_a_response() {
        let id = identity(DEFAULT_API_BASE_URL, "1.2.3", "100-5");
        let mut value = serde_json::to_value(DaemonResponse {
            ok: true,
            data: None,
            error: None,
        })
        .unwrap();
        id.tag(&mut value);
        assert_eq!(DaemonIdentity::from_tagged(&value), Some(id));
        let resp: DaemonResponse = serde_json::from_value(value).unwrap();
        assert!(resp.ok);
    }

    #[test]
    fn partially_tagged_daemons_have_no_identity() {
        // Pre-override daemons tag nothing; the first override build tagged
        // only the base. Both count as a mismatch.
        assert_eq!(
            DaemonIdentity::from_tagged(&serde_json::json!({"ok": false})),
            None
        );
        let base_only = serde_json::json!({"ok": true, "api_base": DEFAULT_API_BASE_URL});
        assert_eq!(DaemonIdentity::from_tagged(&base_only), None);
        let no_build =
            serde_json::json!({"api_base": DEFAULT_API_BASE_URL, "cli_version": "1.2.3"});
        assert_eq!(DaemonIdentity::from_tagged(&no_build), None);
    }

    #[test]
    fn any_identity_difference_is_a_mismatch() {
        let current = identity(DEFAULT_API_BASE_URL, "1.2.3", "100-5");
        assert_eq!(current, identity(DEFAULT_API_BASE_URL, "1.2.3", "100-5"));
        assert_ne!(current, identity(DEFAULT_API_BASE_URL, "1.2.2", "100-5"));
        assert_ne!(current, identity(DEFAULT_API_BASE_URL, "1.2.3", "100-6"));
        assert_ne!(current, identity("http://127.0.0.1:8080", "1.2.3", "100-5"));
    }

    #[test]
    fn daemon_refuses_requests_from_other_versions_or_builds() {
        let daemon = identity(DEFAULT_API_BASE_URL, "1.2.3", "100-5");
        let request = |version: Option<&str>, build: Option<&str>| DaemonRequest {
            command: "search".into(),
            api_base: Some(DEFAULT_API_BASE_URL.into()),
            cli_version: version.map(Into::into),
            build: build.map(Into::into),
            ..Default::default()
        };
        assert!(!daemon.refuses(&request(Some("1.2.3"), Some("100-5"))));
        assert!(daemon.refuses(&request(Some("1.3.0"), Some("100-5"))));
        assert!(daemon.refuses(&request(Some("1.2.3"), Some("101-5"))));
        // Older clients without the tags only send fields this daemon knows.
        assert!(!daemon.refuses(&request(None, None)));
    }

    #[test]
    fn build_id_changes_when_the_executable_is_rebuilt() {
        let dir = std::env::temp_dir().join(format!("kn-build-id-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("keenable");
        std::fs::write(&exe, b"build one").unwrap();
        let first = build_id_of(&exe);
        assert_eq!(first, build_id_of(&exe), "stable for an unchanged file");

        // Same size, later mtime: a rebuild that happens to be byte-for-byte
        // the same length still differs.
        std::fs::write(&exe, b"build two").unwrap();
        let file = std::fs::File::options().write(true).open(&exe).unwrap();
        file.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(5))
            .unwrap();
        let second = build_id_of(&exe);
        assert_ne!(first, second);

        // Different size.
        std::fs::write(&exe, b"a longer third build").unwrap();
        assert_ne!(second, build_id_of(&exe));

        assert_eq!(build_id_of(&dir.join("missing")), "unknown");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn current_identity_reports_this_build() {
        let id = DaemonIdentity::current();
        assert_eq!(id.cli_version, env!("CARGO_PKG_VERSION"));
        assert_eq!(id.build, build_id_of(&std::env::current_exe().unwrap()));
        assert_ne!(id.build, "unknown");
    }

    #[test]
    fn untagged_requests_are_served_only_on_the_default_base() {
        // An older CLI always means the default base.
        assert!(!refuses_base(None, DEFAULT_API_BASE_URL));
        assert!(refuses_base(None, "http://127.0.0.1:8080"));
    }

    #[test]
    fn fetch_with_a_body_is_a_post_with_the_session_header() {
        let client = reqwest::Client::new();
        let req = DaemonRequest {
            command: "fetch".into(),
            body: Some(serde_json::json!({"urls": ["https://example.com"]})),
            session_id: Some("sess-1".into()),
            ..Default::default()
        };
        for (authenticated, path) in [(true, "/v1/fetch"), (false, "/v1/fetch/public")] {
            let built = req
                .fetch_request(&client, "https://api.example", authenticated)
                .unwrap()
                .build()
                .unwrap();
            assert_eq!(built.method(), reqwest::Method::POST);
            assert_eq!(built.url().as_str(), format!("https://api.example{path}"));
            assert_eq!(built.headers()[SESSION_ID_HEADER], "sess-1");
            let body: Value =
                serde_json::from_slice(built.body().unwrap().as_bytes().unwrap()).unwrap();
            assert_eq!(body, serde_json::json!({"urls": ["https://example.com"]}));
        }
    }

    #[test]
    fn fetch_without_a_body_builds_no_request() {
        let client = reqwest::Client::new();
        assert!(
            DaemonRequest::default()
                .fetch_request(&client, "https://api.example", false)
                .is_none()
        );
    }

    #[test]
    fn probe_classifies_the_handshake_answer() {
        let tagged = r#"{"ok":true,"data":null,"error":null,"api_base":"https://api.keenable.ai","cli_version":"9.9.9","build":"1-2"}"#;
        assert_eq!(
            DaemonProbe::from_answer(Some(tagged), Some(42)),
            DaemonProbe::Running {
                pid: Some(42),
                identity: Some(DaemonIdentity {
                    api_base: "https://api.keenable.ai".into(),
                    cli_version: "9.9.9".into(),
                    build: "1-2".into(),
                }),
            }
        );
        // An older daemon answers the handshake untagged: running, identity unknown.
        let untagged = r#"{"ok":false,"data":null,"error":"Unknown command: identity"}"#;
        assert_eq!(
            DaemonProbe::from_answer(Some(untagged), None),
            DaemonProbe::Running {
                pid: None,
                identity: None
            }
        );
        // No answer, or garbage: it accepted the connection but isn't serving.
        assert_eq!(
            DaemonProbe::from_answer(None, Some(7)),
            DaemonProbe::Unresponsive { pid: Some(7) }
        );
        // Valid JSON that is not a daemon response doesn't count either.
        for answer in ["not json", "null", "{}", "[]", r#"{"ok":"yes"}"#] {
            assert_eq!(
                DaemonProbe::from_answer(Some(answer), None),
                DaemonProbe::Unresponsive { pid: None },
                "{answer}"
            );
        }
    }

    #[test]
    fn each_request_carries_its_own_timeout_over_the_clients_60s() {
        assert_eq!(
            crate::api::CLIENT_TIMEOUT,
            std::time::Duration::from_secs(60)
        );
        assert_eq!(
            crate::retry::DEFAULT_TIMEOUT_SECS,
            30,
            "search and fetch default to 30s per attempt"
        );
        let client = reqwest::Client::new();
        let built = |req: &DaemonRequest| {
            req.with_timeout(client.post("https://api.example/v1/search"))
                .build()
                .unwrap()
                .timeout()
                .copied()
        };
        let search = DaemonRequest {
            command: "search".into(),
            timeout_secs: Some(crate::retry::DEFAULT_TIMEOUT_SECS),
            ..Default::default()
        };
        assert_eq!(built(&search), Some(std::time::Duration::from_secs(30)));
        assert_eq!(search.answer_wait(), std::time::Duration::from_secs(45));
        let fetch = DaemonRequest {
            command: "fetch".into(),
            body: Some(serde_json::json!({"urls": ["https://a.example/"]})),
            timeout_secs: Some(30),
            ..Default::default()
        };
        let request = fetch
            .fetch_request(&client, "https://api.example", true)
            .unwrap()
            .build()
            .unwrap();
        assert_eq!(request.timeout(), Some(&std::time::Duration::from_secs(30)));
        // A client from before --timeout: the daemon client's 60s, and an
        // answer wait that covers it.
        let legacy = DaemonRequest {
            command: "search".into(),
            ..Default::default()
        };
        assert_eq!(built(&legacy), None);
        assert_eq!(legacy.answer_wait(), std::time::Duration::from_secs(75));
    }
}
