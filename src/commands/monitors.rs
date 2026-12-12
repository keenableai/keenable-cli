//! The Live Monitors calls (`/v2/monitors`) shared by `keenable monitors`:
//! the request, the key, the delete confirmation and the output.
//!
//! Monitors need an API key: there is no keyless endpoint. Every call goes
//! straight to the API, never through the daemon: the daemon retries a failed
//! round-trip directly, which is only safe for reads, and a create or delete
//! sent twice would act twice.

use reqwest::Method;
use serde_json::Value;

use crate::api::{ApiError, api_key_client, api_url, handle_response};
use crate::commands::search::{handle_api_error, key_override_or_exit, stored_key_not_used};
use crate::config;
use crate::filter::Shape;
use crate::net;
use crate::output::{Output, print_result};
use crate::ui;

/// `key=value` from `--metadata`.
pub fn parse_metadata(raw: &str) -> Result<(String, String), String> {
    match raw.split_once('=') {
        Some((k, v)) if !k.trim().is_empty() => Ok((k.trim().to_string(), v.to_string())),
        _ => Err(format!("expected key=value, got {raw:?}")),
    }
}

/// One request to the Monitors API.
#[derive(Debug)]
pub struct Call {
    pub method: Method,
    pub path: String,
    pub query: Vec<(String, String)>,
    pub body: Option<Value>,
    pub idempotency_key: Option<String>,
    /// The hint for a 404 `not_found`, naming CLI commands.
    pub not_found_hint: Option<String>,
    /// For a list: the command rebuilt from its flags, without `--cursor`
    /// and `-p`, when every value is `paste_safe`.
    pub next_page: Option<String>,
}

impl Call {
    pub(super) fn new(method: Method, path: String) -> Self {
        Call {
            method,
            path,
            query: Vec::new(),
            body: None,
            idempotency_key: None,
            not_found_hint: None,
            next_page: None,
        }
    }

    /// Attach the not-found hint of a command on monitor `id`.
    pub(super) fn on_monitor(mut self, id: &str) -> Self {
        self.not_found_hint = Some(not_found_hint(id));
        self
    }

    pub(super) fn param(mut self, name: &str, value: Option<impl ToString>) -> Self {
        if let Some(v) = value {
            self.query.push((name.to_string(), v.to_string()));
        }
        self
    }
}

/// Percent-encodes everything but the unreserved characters, so a value
/// stays one path segment.
pub(super) fn segment(raw: &str) -> String {
    raw.trim()
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// `id` when it is a plain monitor id, safe to print into a command; else
/// the `<ID>` placeholder.
pub(super) fn printable_id(id: &str) -> &str {
    let id = id.trim();
    if crate::api::is_plain_monitor_id(id) {
        id
    } else {
        "<ID>"
    }
}

/// The CLI's hint for a monitor that isn't there: the API's own text names
/// the REST route and says to retry.
pub(super) fn not_found_hint(id: &str) -> String {
    format!(
        "Run `keenable monitors list` to see your monitors, or `keenable monitors restore {}` if you deleted it in the last 30 days.",
        printable_id(id)
    )
}

fn key_required() -> ApiError {
    ApiError {
        error: "API key required".into(),
        error_type: Some("authentication_error".into()),
        message: Some("Monitors need an API key; there is no keyless access.".into()),
        transport_hint: Some(
            "Run `keenable login`, or pass a key with --api-key or KEENABLE_API_KEY.".into(),
        ),
        ..Default::default()
    }
}

/// The key this command sends: the override, else the one stored for this
/// API base. Exits in the command's output format when there is none.
fn key_or_exit(api_key_override: Option<String>, output: Output) -> String {
    if let Some(key) = api_key_override {
        return key;
    }
    if config::home_dir().is_none() {
        let err = ApiError::no_home();
        handle_api_error((err, false), output);
    }
    if let config::StoredKey::OtherBase { saved_for } = config::stored_key() {
        handle_api_error((stored_key_not_used(&saved_for), false), output);
    }
    match config::get_api_key() {
        Some(key) => key.trim().to_string(),
        None => handle_api_error((key_required(), false), output),
    }
}

async fn send(call: &Call, key: &str) -> Result<Value, Box<ApiError>> {
    net::check_cert_file().map_err(|e| Box::new(ApiError::from(e)))?;
    let client = api_key_client(key).map_err(|e| Box::new(ApiError::from(e)))?;
    let mut req = client
        .request(call.method.clone(), api_url(&call.path))
        .query(&call.query);
    if let Some(body) = &call.body {
        req = req.json(body);
    } else if call.method == Method::POST {
        req = req.header(reqwest::header::CONTENT_LENGTH, 0);
    }
    if let Some(k) = &call.idempotency_key {
        req = req.header("Idempotency-Key", k);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| Box::new(ApiError::from_transport(&e)))?;
    handle_response(resp).await
}

/// Which pretty view a response gets.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum View {
    /// A list of monitors (`data`), with the `--cursor` hint.
    List,
    /// A list of deliveries (`data`), with the `--after` hint.
    DeliveryList,
    /// One object.
    Plain,
}

impl View {
    /// Where the items are for `--fields`: each element of `data` in a list
    /// answer, else the answer itself.
    pub fn shape(self) -> Shape {
        match self {
            Self::List | Self::DeliveryList => Shape::Items("data"),
            Self::Plain => Shape::Object,
        }
    }
}

/// Run a call and print the answer on stdout: YAML, compact JSON with
/// `--json`, or a readable view with `-p` (its header and hints on stderr).
pub async fn run(call: Call, view: View, output: Output, api_key: Option<&str>) {
    let key = key_or_exit(key_override_or_exit(api_key, output), output);
    run_with_key(call, view, output, &key).await;
}

/// `run` with the key already resolved.
async fn run_with_key(call: Call, view: View, output: Output, key: &str) {
    match send(&call, key).await {
        Ok(data) if output.is_human() => print_pretty(view, &data, call.next_page.as_deref()),
        Ok(data) => {
            // `--fields` / `--jq` can leave the one-time webhook secret out
            // of stdout; it is never lost: stderr gets it, as with `-p`.
            if let (Some(secret), Some(_)) = (
                data["webhook"]["secret"].as_str(),
                crate::filter::installed(),
            ) {
                ui::warning_line(&format!(
                    "webhook secret: {} (store it now: it is not shown again)",
                    ui::one_line(secret)
                ));
            }
            print_result(&data, output, view.shape());
        }
        Err(mut e) => {
            if let Some(hint) = &call.not_found_hint
                && e.status == 404
                && e.code.as_deref() == Some("not_found")
            {
                e.command_hint = Some(hint.clone());
                // The catalog's generic fix says to correct and retry, which
                // never fixes a missing monitor. Replace a sent fix with the
                // CLI hint; never add one the server didn't send.
                if e.fix.is_some() {
                    e.fix = e.hint(true);
                }
            }
            handle_api_error((*e, true), output)
        }
    }
}

/// A monitor's name, or for an unnamed one its search query.
fn monitor_name(m: &Value) -> Option<&str> {
    m["name"].as_str().or_else(|| m["search"]["query"].as_str())
}

/// How the confirmation names the monitor: `"<name>" (<id>)` when its name
/// (or, unnamed, its search query) is known, else the id alone.
fn monitor_label(id: &str, monitor: Option<&Value>) -> String {
    let name = monitor
        .and_then(monitor_name)
        .map(str::trim)
        .filter(|n| !n.is_empty());
    match name {
        Some(name) => format!("\"{}\" ({})", ui::one_line(name), ui::one_line(id)),
        None => ui::one_line(id),
    }
}

/// Run `delete`, after a confirmation unless `yes`. Only the explicit flag
/// skips it: `KEENABLE_YES` does not, so a variable set once for CI or for
/// `configure-mcp` never approves a delete. Without a terminal to ask on
/// (stdin and stderr), or when the prompt fails, it stops with exit 1
/// (`code: confirmation_required`) instead of deleting; only an answered
/// "no" exits 0. Before asking, a read-only GET names the monitor in the
/// prompt and the refusal (best effort: the id alone when it fails).
pub(super) async fn delete(id: &str, yes: bool, output: Output, api_key: Option<&str>) {
    let key = key_or_exit(key_override_or_exit(api_key, output), output);
    let call =
        |method: Method| Call::new(method, format!("/v2/monitors/{}", segment(id))).on_monitor(id);
    if !yes {
        let monitor = send(&call(Method::GET), &key).await.ok();
        let label = monitor_label(id, monitor.as_ref());
        let refusal = || ApiError {
            error: "Confirmation required".into(),
            code: Some("confirmation_required".into()),
            message: Some(format!("Delete {label}? It can be restored for 30 days.")),
            transport_hint: Some("Confirm with the user before passing --yes.".into()),
            ..Default::default()
        };
        use std::io::IsTerminal;
        if !std::io::stdin().is_terminal() || !std::io::stderr().is_terminal() {
            handle_api_error((refusal(), true), output);
        }
        let answer = dialoguer::Confirm::new()
            .with_prompt(format!("Delete {label}? It can be restored for 30 days"))
            .default(false)
            .interact();
        match answer {
            Ok(true) => {}
            Ok(false) => {
                ui::info("Nothing deleted.");
                return;
            }
            Err(_) => handle_api_error((refusal(), true), output),
        }
    }
    run_with_key(call(Method::DELETE), View::Plain, output, &key).await;
}

/// A value that pastes unchanged into POSIX shells, zsh and PowerShell
/// as the `=value` of an attached `--flag=value`: no quoting, globbing,
/// `~` / `=` expansion (zsh MAGIC_EQUAL_SUBST) or PowerShell array or
/// splat syntax, and no leading `/`, which Git Bash rewrites as a Windows
/// path. A leading `-` is fine in the attached form.
pub(super) fn paste_safe(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with(['=', '/'])
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+/=-".contains(&b))
}

/// What the pretty list prints when `has_more` is true.
#[derive(Debug, PartialEq)]
enum NextPage {
    /// The whole next command.
    Command(String),
    /// `--cursor=<cursor>`, to put in the same command in place of any cursor.
    Arg(String),
    /// A cursor that needs quoting: read it from the output.
    Unpastable,
    /// `has_more` without a cursor: nothing to page with.
    NoCursor,
}

/// The next page for a list answer; None on the last page. `command` is
/// the list command rebuilt from its flags, when it is safe to print.
fn next_page(data: &Value, command: Option<&str>) -> Option<NextPage> {
    if data["has_more"] != true {
        return None;
    }
    let cursor = data["next_cursor"].as_str().filter(|c| !c.is_empty());
    Some(match cursor {
        None => NextPage::NoCursor,
        Some(c) if !paste_safe(c) => NextPage::Unpastable,
        Some(c) => match command {
            Some(command) => NextPage::Command(format!("{command} --cursor={c} -p")),
            None => NextPage::Arg(format!("--cursor={c}")),
        },
    })
}

fn list_of(data: &Value) -> &[Value] {
    data["data"].as_array().map(Vec::as_slice).unwrap_or(&[])
}

/// The readable view of a response: the answer as YAML on stdout; the
/// header, the one-time webhook secret and the paging hint on stderr.
fn print_pretty(view: View, data: &Value, command: Option<&str>) {
    ui::header("keenable monitors");
    // The secret first, on stderr: it is shown only once, and a failed or
    // discarded stdout must not lose it.
    if let Some(secret) = data["webhook"]["secret"].as_str() {
        ui::warning(&format!(
            "Webhook secret: {} (store it now: it is not shown again)",
            ui::one_line(secret)
        ));
        eprintln!();
    }
    let yaml = Output::Yaml.render(data);
    ui::out_indented(&ui::printable(&yaml), "   ");
    if view == View::List
        && let Some(next) = next_page(data, command)
    {
        // Commands go on a line of their own, never wrapped.
        match next {
            NextPage::Command(command) => {
                ui::hint("More monitors:");
                eprintln!("    {command}");
            }
            NextPage::Arg(arg) => {
                ui::hint("More monitors: rerun with this in place of any --cursor:");
                eprintln!("    {arg}");
            }
            NextPage::Unpastable => {
                ui::hint("More monitors: rerun with --cursor set to next_cursor above.")
            }
            NextPage::NoCursor => ui::hint("More monitors exist, but the API sent no next_cursor."),
        }
    } else if view == View::DeliveryList
        && data["has_more"] == true
        && let Some(id) = list_of(data).last().and_then(|item| item["id"].as_str())
    {
        ui::hint(&format!("More: add --after {}", ui::one_line(id)));
    }
    eprintln!();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_needs_a_key() {
        assert_eq!(
            parse_metadata("team=a=b"),
            Ok(("team".into(), "a=b".into()))
        );
        assert!(parse_metadata("=x").is_err());
        assert!(parse_metadata("novalue").is_err());
    }

    #[test]
    fn ids_stay_one_path_segment() {
        assert_eq!(segment("mon_1"), "mon_1");
        assert_eq!(segment("../stats"), "..%2Fstats");
        assert_eq!(segment("a b"), "a%20b");
    }

    #[test]
    fn a_missing_key_is_an_authentication_error_with_a_login_hint() {
        let e = key_required();
        assert_eq!(e.exit_code(), crate::api::exit_code::AUTH);
        assert!(e.hint(false).unwrap().contains("keenable login"));
        let v = e.to_machine_value(false);
        assert!(v.get("status").is_none(), "{v}");
    }

    #[test]
    fn not_found_hint_names_cli_commands_and_only_plain_ids() {
        let hint = not_found_hint("mon_doesnotexist");
        assert!(hint.contains("`keenable monitors list`"), "{hint}");
        assert!(
            hint.contains("`keenable monitors restore mon_doesnotexist`"),
            "{hint}"
        );
        assert!(!hint.contains("/v2/"), "{hint}");
        assert!(!hint.contains("retry"), "{hint}");
        for odd in ["mon_", "mon_1;rm -rf", "--help", "x"] {
            assert!(not_found_hint(odd).contains("restore <ID>`"), "{odd}");
        }
    }

    #[test]
    fn paste_safe_values_need_no_quoting_in_any_shell() {
        for ok in ["cur_2.50", "-x", "abc==", "a/b+c", "team=research"] {
            assert!(paste_safe(ok), "{ok}");
        }
        for odd in [
            "", "a b", "it's", "a$b", "a,b", "a;b", "a`b", "~/p", "a~b", "=x", "@a", "/draft",
        ] {
            assert!(!paste_safe(odd), "{odd}");
        }
    }

    #[test]
    fn the_next_page_follows_has_more_and_the_cursor() {
        let page = |more: bool, cursor: Value| serde_json::json!({"data": [], "has_more": more, "next_cursor": cursor});
        let list = Some("keenable monitors list --limit=1");
        assert_eq!(
            next_page(&page(true, "cur_3".into()), list),
            Some(NextPage::Command(
                "keenable monitors list --limit=1 --cursor=cur_3 -p".into()
            ))
        );
        assert_eq!(
            next_page(&page(true, "-x".into()), None),
            Some(NextPage::Arg("--cursor=-x".into()))
        );
        assert_eq!(next_page(&page(false, "cur_3".into()), list), None);
        for odd in ["~/p", "=x", "a b"] {
            assert_eq!(
                next_page(&page(true, odd.into()), list),
                Some(NextPage::Unpastable),
                "{odd}"
            );
        }
        for missing in [Value::Null, "".into()] {
            assert_eq!(
                next_page(&page(true, missing), list),
                Some(NextPage::NoCursor)
            );
        }
        let no_key = serde_json::json!({"data": [], "has_more": true});
        assert_eq!(next_page(&no_key, list), Some(NextPage::NoCursor));
    }

    #[test]
    fn the_delete_prompt_names_the_monitor() {
        let m = serde_json::json!({"name": "Rust releases"});
        assert_eq!(
            monitor_label("mon_1", Some(&m)),
            "\"Rust releases\" (mon_1)"
        );
        let unnamed = serde_json::json!({"search": {"query": "AI Act"}});
        assert_eq!(monitor_label("mon_1", Some(&unnamed)), "\"AI Act\" (mon_1)");
        assert_eq!(monitor_label("mon_1", None), "mon_1");
    }
}
