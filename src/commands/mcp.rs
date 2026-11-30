//! `keenable mcp`: a stdio MCP server that bridges to Keenable's hosted MCP
//! server over Streamable HTTP. It reads newline-delimited JSON-RPC from
//! stdin, POSTs each message to `/mcp` (with a key) or `/mcp-public`
//! (without), and writes every JSON-RPC message of the answer
//! (`application/json`, or the `data` of each `text/event-stream` event) to
//! stdout as one line. Nothing else ever goes to stdout; diagnostics go to
//! stderr, per request only with `-v`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{Semaphore, mpsc};
use tokio::task::JoinSet;

use crate::api::{self, ApiError};
use crate::commands::search;
use crate::config;
use crate::net;
use crate::output::Output;
use crate::ui;

/// The longest stdin line (one JSON-RPC message). The hosted server takes
/// 256 KB per message, so this only stops a runaway writer.
pub const MAX_MESSAGE_BYTES: usize = 4 * 1024 * 1024;
/// The largest answer read from the server: one JSON body, or one event.
const MAX_ANSWER_BYTES: usize = 16 * 1024 * 1024;
/// Messages forwarded at once; the next waits for a free slot.
const MAX_IN_FLIGHT: usize = 16;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// The longest wait for the next bytes of an answer.
const READ_TIMEOUT: Duration = Duration::from_secs(300);
/// The session DELETE on stdin EOF: best effort, never a long wait.
const DELETE_TIMEOUT: Duration = Duration::from_secs(5);
/// JSON-RPC code of the errors the bridge writes for a failed HTTP call.
const BRIDGE_ERROR: i64 = -32000;
const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;

const ACCEPT: &str = "application/json, text/event-stream";
const SESSION_HEADER: &str = "mcp-session-id";
const PROTOCOL_HEADER: &str = "mcp-protocol-version";

/// Shown on stderr when stdin is a terminal: the command still runs (it
/// waits for JSON-RPC lines), but a person probably wanted something else.
const TERMINAL_NOTE: &str = "keenable mcp is an MCP server on stdin/stdout, started by an MCP client. It reads one JSON-RPC message per line; press Ctrl-D to stop.";

/// The session the server opened, if any: `Mcp-Session-Id` from the
/// initialize answer, and the protocol version it agreed on.
#[derive(Default, Debug, Clone)]
struct Session {
    id: Option<String>,
    protocol_version: Option<String>,
}

struct Bridge {
    client: reqwest::Client,
    url: String,
    authenticated: bool,
    session: Mutex<Session>,
    out: mpsc::UnboundedSender<String>,
}

pub async fn mcp(api_key_flag: Option<&str>) {
    let key = resolve_key(api_key_flag).unwrap_or_else(|e| fatal(&e, false));
    let authenticated = key.is_some();
    let url = api::api_url(if authenticated { "/mcp" } else { "/mcp-public" });
    let client = api::mcp_client(key.as_deref(), CONNECT_TIMEOUT, READ_TIMEOUT)
        .unwrap_or_else(|e| fatal(&ApiError::from(e), authenticated));
    log(&format!(
        "forwarding to {url} ({})",
        if authenticated {
            "with an API key"
        } else {
            "keyless"
        }
    ));
    if std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        ui::hint(TERMINAL_NOTE);
    }
    let stdin = tokio::io::BufReader::new(tokio::io::stdin());
    run(stdin, tokio::io::stdout(), client, url, authenticated).await;
}

/// The key, resolved like search's: `--api-key`, then `KEENABLE_API_KEY`
/// (a blank one warns), then the key stored for this API base. Only the
/// production key stored while `KEENABLE_API_URL` points elsewhere is an
/// error, never sent there.
fn resolve_key(flag: Option<&str>) -> Result<Option<String>, Box<ApiError>> {
    if let Some(key) = search::key_override_checked(flag, Output::Pretty)? {
        return Ok(Some(key));
    }
    match config::stored_key() {
        config::StoredKey::Usable(key) => Ok(Some(key)),
        config::StoredKey::OtherBase { saved_for } => {
            Err(Box::new(search::stored_key_not_used(&saved_for)))
        }
        config::StoredKey::None => Ok(None),
    }
}

/// A setup error before any message is read: stderr only, exit 1.
fn fatal(err: &ApiError, authenticated: bool) -> ! {
    ui::error(&err.display());
    if let Some(hint) = err.hint(authenticated) {
        ui::hint(&hint);
    }
    std::process::exit(1)
}

/// A diagnostic line on stderr, only with `-v`.
fn log(msg: &str) {
    if net::verbose() {
        eprintln!("keenable mcp: {}", ui::one_line(msg));
    }
}

/// The bridge loop: forward every stdin line, then, at EOF, wait for the
/// answers still on their way, end the session and flush stdout.
async fn run<R, W>(
    mut input: R,
    output: W,
    client: reqwest::Client,
    url: String,
    authenticated: bool,
) where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let (tx, rx) = mpsc::unbounded_channel();
    let writer = tokio::spawn(write_lines(output, rx));
    let bridge = Arc::new(Bridge {
        client,
        url,
        authenticated,
        session: Mutex::new(Session::default()),
        out: tx,
    });
    let slots = Arc::new(Semaphore::new(MAX_IN_FLIGHT));
    let mut tasks = JoinSet::new();
    loop {
        let line = match read_message(&mut input, MAX_MESSAGE_BYTES).await {
            Ok(Some(Line::Message(line))) => line,
            Ok(Some(Line::TooLong)) => {
                bridge.emit(&error_response(
                    Value::Null,
                    INVALID_REQUEST,
                    &format!("Message over {MAX_MESSAGE_BYTES} bytes; not forwarded"),
                    None,
                ));
                continue;
            }
            Ok(None) => break,
            Err(e) => {
                log(&format!("stdin: {e}"));
                break;
            }
        };
        let text = String::from_utf8_lossy(&line);
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        let message: Value = match serde_json::from_str(text) {
            Ok(message) => message,
            Err(e) => {
                bridge.emit(&error_response(
                    Value::Null,
                    PARSE_ERROR,
                    &format!("Parse error: {e}"),
                    None,
                ));
                continue;
            }
        };
        // Nothing else may start before the session exists: initialize is
        // answered before the next line is read.
        if is_initialize(&message) {
            bridge.forward(message).await;
            continue;
        }
        while tasks.try_join_next().is_some() {}
        let permit = slots.clone().acquire_owned().await.expect("never closed");
        let bridge = bridge.clone();
        tasks.spawn(async move {
            bridge.forward(message).await;
            drop(permit);
        });
    }
    while tasks.join_next().await.is_some() {}
    bridge.end_session().await;
    drop(bridge);
    let _ = writer.await;
}

/// Write each message as one line, in the order they were sent. Stops at
/// the first write error (the client went away).
async fn write_lines<W: AsyncWrite + Unpin>(
    mut output: W,
    mut rx: mpsc::UnboundedReceiver<String>,
) {
    while let Some(line) = rx.recv().await {
        let ok = output.write_all(line.as_bytes()).await.is_ok()
            && output.write_all(b"\n").await.is_ok()
            && output.flush().await.is_ok();
        if !ok {
            return;
        }
    }
}

enum Line {
    Message(Vec<u8>),
    /// Longer than the limit: the rest of the line was skipped.
    TooLong,
}

/// The next line of `input` without its newline, None at EOF. A line over
/// `limit` bytes is read through (never kept) and reported as `TooLong`.
async fn read_message<R: AsyncBufRead + Unpin>(
    input: &mut R,
    limit: usize,
) -> std::io::Result<Option<Line>> {
    let mut line = Vec::new();
    let mut too_long = false;
    loop {
        let buf = input.fill_buf().await?;
        if buf.is_empty() {
            if line.is_empty() && !too_long {
                return Ok(None);
            }
            break;
        }
        let (chunk, done) = match buf.iter().position(|&b| b == b'\n') {
            Some(i) => (&buf[..i], i + 1),
            None => (buf, buf.len()),
        };
        let found_newline = done > chunk.len();
        if !too_long {
            if line.len() + chunk.len() > limit {
                too_long = true;
                line = Vec::new();
            } else {
                line.extend_from_slice(chunk);
            }
        }
        input.consume(done);
        if found_newline {
            break;
        }
    }
    Ok(Some(if too_long {
        Line::TooLong
    } else {
        Line::Message(line)
    }))
}

/// `initialize`, alone or in a batch.
fn is_initialize(message: &Value) -> bool {
    let one = |m: &Value| m["method"] == "initialize" && has_id(m);
    match message {
        Value::Array(items) => items.iter().any(one),
        m => one(m),
    }
}

fn has_id(m: &Value) -> bool {
    m.get("id").is_some_and(|id| !id.is_null())
}

/// The ids of the requests in `message` (a notification or a response to
/// the server has none): each needs an answer on stdout. A message with an
/// id that is not a response counts even without a `method`: the server
/// rejects it (a JSON-RPC error with a null id), and the client still waits
/// for an answer to that id.
fn request_ids(message: &Value) -> Vec<Value> {
    let one = |m: &Value| {
        (has_id(m) && m.get("result").is_none() && m.get("error").is_none())
            .then(|| m["id"].clone())
    };
    match message {
        Value::Array(items) => items.iter().filter_map(one).collect(),
        m => one(m).into_iter().collect(),
    }
}

fn error_response(id: Value, code: i64, message: &str, data: Option<Value>) -> Value {
    let mut error = json!({ "code": code, "message": message });
    if let Some(data) = data {
        error["data"] = data;
    }
    json!({ "jsonrpc": "2.0", "id": id, "error": error })
}

/// A JSON-RPC response (`result` or `error`), the only kind of error body
/// passed through as sent.
fn is_response(value: &Value) -> bool {
    value["jsonrpc"] == "2.0" && (value.get("result").is_some() || value.get("error").is_some())
}

impl Bridge {
    fn emit(&self, message: &Value) {
        // serde_json writes no newline inside a value: one message, one line.
        let _ = self.out.send(message.to_string());
    }

    /// Emit `message` (an answer from the server), remember the protocol
    /// version an initialize result agreed on, and tick off answered ids.
    fn deliver(&self, message: &Value, pending: &mut Vec<Value>, init: bool) {
        let items: Vec<&Value> = match message {
            Value::Array(items) => items.iter().collect(),
            m => vec![m],
        };
        for item in items {
            if let Some(id) = item.get("id") {
                pending.retain(|p| p != id);
            }
            if init && let Some(version) = item["result"]["protocolVersion"].as_str() {
                self.session.lock().unwrap().protocol_version = Some(version.to_string());
            }
        }
        self.emit(message);
    }

    /// One error per request id still waiting.
    fn fail(&self, pending: &[Value], message: &str, data: Option<Value>) {
        for id in pending {
            self.emit(&error_response(
                id.clone(),
                BRIDGE_ERROR,
                message,
                data.clone(),
            ));
        }
    }

    fn fail_with(&self, pending: &[Value], err: &ApiError) {
        let data = err.to_machine_value(self.authenticated);
        self.fail(pending, &err.summary_line(), Some(data));
    }

    async fn forward(&self, message: Value) {
        let init = is_initialize(&message);
        let mut pending = request_ids(&message);
        let method = match &message {
            Value::Array(items) => format!("batch of {}", items.len()),
            m => m["method"].as_str().unwrap_or("response").to_string(),
        };
        let mut req = self
            .client
            .post(&self.url)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header(reqwest::header::ACCEPT, ACCEPT)
            .body(message.to_string());
        if !init {
            let session = self.session.lock().unwrap().clone();
            if let Some(id) = &session.id {
                req = req.header(SESSION_HEADER, id);
            }
            if let Some(version) = &session.protocol_version {
                req = req.header(PROTOCOL_HEADER, version);
            }
        }
        let resp = match req.send().await {
            Ok(resp) => resp,
            Err(e) => {
                let err = ApiError::from_transport_at(&e, &self.url);
                log(&format!("{method}: {}", err.summary_line()));
                self.fail_with(&pending, &err);
                return;
            }
        };
        let status = resp.status();
        log(&format!("{method}: HTTP {}", status.as_u16()));
        if !status.is_success() {
            self.http_error(resp, &pending).await;
            return;
        }
        if init {
            let session_id = resp
                .headers()
                .get(SESSION_HEADER)
                .and_then(|v| v.to_str().ok())
                .filter(|v| is_session_id(v))
                .map(str::to_string);
            let mut session = self.session.lock().unwrap();
            session.id = session_id;
            session.protocol_version = None;
        }
        let event_stream = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|ct| {
                ct.trim()
                    .to_ascii_lowercase()
                    .starts_with("text/event-stream")
            });
        let outcome = if event_stream {
            self.read_events(resp, &mut pending, init).await
        } else {
            self.read_json(resp, &mut pending, init).await
        };
        match outcome {
            Ok(()) if pending.is_empty() => {}
            Ok(()) => self.fail(
                &pending,
                &format!(
                    "The Keenable MCP server sent no answer to this request (HTTP {})",
                    status.as_u16()
                ),
                None,
            ),
            Err(err) => {
                log(&format!("{method}: {}", err.summary_line()));
                self.fail_with(&pending, &err);
            }
        }
    }

    /// An `application/json` answer (or none: a 202 to a notification).
    async fn read_json(
        &self,
        mut resp: reqwest::Response,
        pending: &mut Vec<Value>,
        init: bool,
    ) -> Result<(), ApiError> {
        let mut body = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|e| transport(&e, &self.url))? {
            if body.len() + chunk.len() > MAX_ANSWER_BYTES {
                return Err(bad_answer(&format!(
                    "the answer is over {MAX_ANSWER_BYTES} bytes"
                )));
            }
            body.extend_from_slice(&chunk);
        }
        if body.iter().all(u8::is_ascii_whitespace) {
            return Ok(());
        }
        let message: Value = serde_json::from_slice(&body)
            .map_err(|e| bad_answer(&format!("the answer is not JSON ({e})")))?;
        self.deliver(&message, pending, init);
        Ok(())
    }

    /// A `text/event-stream` answer: each event's data is one message. Stops
    /// once every request is answered, so a stream left open never hangs.
    async fn read_events(
        &self,
        mut resp: reqwest::Response,
        pending: &mut Vec<Value>,
        init: bool,
    ) -> Result<(), ApiError> {
        let mut parser = SseParser::default();
        let expected = !pending.is_empty();
        while let Some(chunk) = resp.chunk().await.map_err(|e| transport(&e, &self.url))? {
            let events = parser
                .push(&chunk)
                .map_err(|()| bad_answer(&format!("an event is over {MAX_ANSWER_BYTES} bytes")))?;
            for data in events {
                match serde_json::from_str::<Value>(&data) {
                    Ok(message) => self.deliver(&message, pending, init),
                    Err(e) => log(&format!("skipped an event that is not JSON ({e})")),
                }
            }
            if expected && pending.is_empty() {
                break;
            }
        }
        Ok(())
    }

    /// A non-2xx answer. A JSON-RPC error body (the hosted server sends one
    /// for most failures) passes through, with the request's id when the
    /// server could not read one; anything else (an auth error, a gateway
    /// page) becomes a JSON-RPC error carrying the CLI's error object.
    async fn http_error(&self, resp: reqwest::Response, pending: &[Value]) {
        let (err, body, _) = api::error_response(resp).await;
        log(&err.summary_line());
        if let Some(mut body) = body.filter(is_response) {
            if pending.is_empty() {
                return;
            }
            if body["id"].is_null() && pending.len() == 1 {
                body["id"] = pending[0].clone();
            }
            if pending.iter().any(|id| *id == body["id"]) {
                let mut left = pending.to_vec();
                self.deliver(&body, &mut left, false);
                self.fail_with(&left, &err);
                return;
            }
        }
        let mut data = err.to_machine_value(self.authenticated);
        data["http_status"] = json!(err.status);
        self.fail(pending, &err.summary_line(), Some(data));
    }

    /// Close the session the server opened (stdin EOF). Best effort: a
    /// server that keeps no sessions answers 405, which is fine.
    async fn end_session(&self) {
        let session = self.session.lock().unwrap().clone();
        let Some(id) = session.id else {
            return;
        };
        let mut req = self
            .client
            .delete(&self.url)
            .header(SESSION_HEADER, id)
            .timeout(DELETE_TIMEOUT);
        if let Some(version) = &session.protocol_version {
            req = req.header(PROTOCOL_HEADER, version);
        }
        match req.send().await {
            Ok(resp) => log(&format!("session ended: HTTP {}", resp.status().as_u16())),
            Err(e) => log(&format!(
                "session end failed: {}",
                ApiError::from_transport_at(&e, &self.url).summary_line()
            )),
        }
    }
}

/// A session id as the spec allows it: visible ASCII (0x21 to 0x7E).
fn is_session_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

fn transport(e: &reqwest::Error, url: &str) -> ApiError {
    ApiError::from_transport_at(e, url)
}

fn bad_answer(why: &str) -> ApiError {
    ApiError {
        error: "Unreadable answer from the Keenable MCP server".into(),
        message: Some(format!("{why}.")),
        ..Default::default()
    }
}

/// An incremental `text/event-stream` reader: lines end in LF, CRLF or CR;
/// an empty line ends an event; only `data` lines of events without an
/// `event` field, or with `event: message`, are kept.
#[derive(Default)]
struct SseParser {
    line: Vec<u8>,
    /// The previous chunk ended in CR: a LF that starts the next one is
    /// part of the same line end.
    after_cr: bool,
    data: Vec<String>,
    data_len: usize,
    event: Option<String>,
}

impl SseParser {
    /// Feed `chunk`; returns the data of every event it completed. Err when
    /// a line or an event grows over `MAX_ANSWER_BYTES`.
    fn push(&mut self, chunk: &[u8]) -> Result<Vec<String>, ()> {
        let mut events = Vec::new();
        for &b in chunk {
            if std::mem::take(&mut self.after_cr) && b == b'\n' {
                continue;
            }
            match b {
                b'\n' | b'\r' => {
                    self.after_cr = b == b'\r';
                    let line = std::mem::take(&mut self.line);
                    if let Some(data) = self.line_done(&line)? {
                        events.push(data);
                    }
                }
                _ => {
                    if self.line.len() >= MAX_ANSWER_BYTES {
                        return Err(());
                    }
                    self.line.push(b);
                }
            }
        }
        Ok(events)
    }

    fn line_done(&mut self, line: &[u8]) -> Result<Option<String>, ()> {
        if line.is_empty() {
            let data = std::mem::take(&mut self.data);
            self.data_len = 0;
            let event = self.event.take();
            let keep = event.as_deref().is_none_or(|e| e == "message");
            return Ok((keep && !data.is_empty()).then(|| data.join("\n")));
        }
        let line = String::from_utf8_lossy(line);
        let (field, value) = match line.split_once(':') {
            Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
            None => (line.as_ref(), ""),
        };
        match field {
            "data" => {
                self.data_len += value.len();
                if self.data_len > MAX_ANSWER_BYTES {
                    return Err(());
                }
                self.data.push(value.to_string());
            }
            "event" => self.event = Some(value.to_string()),
            _ => {} // id, retry, comments
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sse_events_split_on_any_line_end_and_across_chunks() {
        let mut p = SseParser::default();
        let mut out = p.push(b"event: message\r\ndata: {\"a\"").unwrap();
        assert!(out.is_empty());
        out.extend(p.push(b":1}\r").unwrap());
        out.extend(p.push(b"\n\r\n: comment\ndata: x\ndata: y\n\n").unwrap());
        assert_eq!(out, vec!["{\"a\":1}".to_string(), "x\ny".to_string()]);
    }

    #[test]
    fn sse_skips_other_event_types_and_empty_events() {
        let mut p = SseParser::default();
        let out = p
            .push(b"event: ping\ndata: 1\n\nid: 7\n\ndata:2\n\n")
            .unwrap();
        assert_eq!(out, vec!["2".to_string()]);
    }

    #[test]
    fn request_ids_skip_notifications_and_responses() {
        let batch = json!([
            {"jsonrpc":"2.0","id":1,"method":"tools/list"},
            {"jsonrpc":"2.0","method":"notifications/initialized"},
            {"jsonrpc":"2.0","id":"x","result":{}},
            {"jsonrpc":"2.0","id":null,"method":"m"}
        ]);
        assert_eq!(request_ids(&batch), vec![json!(1)]);
        // An id without a method still waits for an answer.
        assert_eq!(
            request_ids(&json!({"jsonrpc":"2.0","id":7})),
            vec![json!(7)]
        );
        assert!(request_ids(&json!({"jsonrpc":"2.0","method":"n"})).is_empty());
        assert!(is_initialize(&json!({"id":0,"method":"initialize"})));
        assert!(!is_initialize(&json!({"method":"initialize"})));
    }

    #[test]
    fn session_ids_are_visible_ascii() {
        assert!(is_session_id("abc-123_~"));
        assert!(!is_session_id(""));
        assert!(!is_session_id("a b"));
        assert!(!is_session_id("é"));
    }

    #[tokio::test]
    async fn long_lines_are_skipped_whole() {
        let input = b"12345\nabcdefghij\n\nxy".to_vec();
        let mut r = tokio::io::BufReader::with_capacity(3, &input[..]);
        let mut got = Vec::new();
        while let Some(line) = read_message(&mut r, 6).await.unwrap() {
            got.push(match line {
                Line::Message(m) => String::from_utf8(m).unwrap(),
                Line::TooLong => "<long>".into(),
            });
        }
        assert_eq!(got, vec!["12345", "<long>", "", "xy"]);
    }

    #[test]
    fn errors_are_json_rpc() {
        let e = error_response(json!(3), BRIDGE_ERROR, "boom", Some(json!({"k":1})));
        assert_eq!(
            e,
            json!({"jsonrpc":"2.0","id":3,"error":{"code":-32000,"message":"boom","data":{"k":1}}})
        );
        assert!(is_response(&e));
        assert!(!is_response(&json!({"error":"Unauthorized"})));
    }
}
