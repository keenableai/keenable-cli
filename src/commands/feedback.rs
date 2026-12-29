//! `keenable feedback`: tell Keenable whether a search, fetch, session,
//! monitor or delivery helped, and label single results by their id
//! (`POST /v1/feedback`). Works with or without a key.
//!
//! The API is the only validator: the CLI checks the shape of each flag,
//! never the ids, bounds or comment, so its rules can't drift from the API's.
//! The call goes straight to the API, never through the daemon, which only
//! knows search and fetch.

use clap::{ArgGroup, Args};
use reqwest::header::HeaderValue;
use serde_json::{Map, Value, json};

use crate::OutputArgs;
use crate::api::{self, ApiError, api_key_header, single_send_client};
use crate::commands::search::{handle_api_error, key_override_or_exit, stored_key_not_used};
use crate::commands::status::unreadable_config;
use crate::config;
use crate::filter::Shape;
use crate::net;
use crate::output::{Output, print_result};
use crate::ui;

const PATH: &str = "/v1/feedback";

#[derive(Args)]
#[command(group(
    ArgGroup::new("target")
        .required(true)
        .args(["search", "fetch", "session", "monitor", "delivery"])
))]
#[command(group(ArgGroup::new("rating").required(true).args(["positive", "negative"])))]
pub struct FeedbackArgs {
    /// Rate a search: its id
    #[arg(long, value_name = "ID", value_parser = parse_id)]
    search: Option<String>,

    /// Rate a fetch: its id
    #[arg(long, value_name = "ID", value_parser = parse_id)]
    fetch: Option<String>,

    /// Rate an agent session: the --session-id it sent (once, at the end of the task)
    #[arg(long, value_name = "ID", value_parser = parse_id)]
    session: Option<String>,

    /// Rate a monitor as a whole (mon_…)
    #[arg(long, value_name = "ID", value_parser = parse_id)]
    monitor: Option<String>,

    /// Rate a monitor delivery (dlv_…)
    #[arg(long, value_name = "ID", value_parser = parse_id)]
    delivery: Option<String>,

    /// It helped: the target, taken as a whole, gave what was needed
    #[arg(long)]
    positive: bool,

    /// It didn't help
    #[arg(long)]
    negative: bool,

    /// Label one result by its id: ID:+ (good) or ID:- (bad) (repeatable; search, fetch and delivery only)
    #[arg(long = "result", value_name = "ID:+|-", value_parser = parse_result)]
    results: Vec<ResultLabel>,

    /// What went right or wrong, in a sentence or two (at most 2,000 characters; never keys, tokens or personal data)
    #[arg(long, value_name = "TEXT")]
    comment: Option<String>,

    #[command(flatten)]
    pub output: OutputArgs,

    /// Not accepted with a key as the value (exit 2: other processes can read arguments). Set KEENABLE_API_KEY instead
    #[arg(long = "api-key")]
    pub(crate) api_key: Option<String>,
}

/// One `--result`: a result id and its label.
#[derive(Clone, Debug, PartialEq)]
pub struct ResultLabel {
    id: String,
    positive: bool,
}

/// A target id: trimmed, not empty.
fn parse_id(raw: &str) -> Result<String, String> {
    let id = raw.trim();
    if id.is_empty() {
        return Err("expected an id, got an empty value".into());
    }
    Ok(id.to_string())
}

/// `--result ID:+` or `ID:-`, with ID a result id from the target's
/// output. The label is after the last `:`; the id is only trimmed and
/// checked non-empty.
fn parse_result(raw: &str) -> Result<ResultLabel, String> {
    let err = || {
        format!(
            "expected ID:+ or ID:- with ID a result id from the output (such as <search id>.1), got {raw:?}"
        )
    };
    let (id, sign) = raw.trim().rsplit_once(':').ok_or_else(err)?;
    let id = id.trim();
    let positive = match sign.trim() {
        "+" => true,
        "-" => false,
        _ => return Err(err()),
    };
    if id.is_empty() {
        return Err(err());
    }
    Ok(ResultLabel {
        id: id.to_string(),
        positive,
    })
}

fn rating(positive: bool) -> &'static str {
    if positive { "positive" } else { "negative" }
}

impl FeedbackArgs {
    /// The `(type, id)` of the one target clap let through.
    fn target(&self) -> (&'static str, &str) {
        [
            ("search", &self.search),
            ("fetch", &self.fetch),
            ("session", &self.session),
            ("monitor", &self.monitor),
            ("delivery", &self.delivery),
        ]
        .into_iter()
        .find_map(|(kind, id)| id.as_deref().map(|id| (kind, id)))
        .expect("clap requires one target")
    }

    /// The request body. A blank comment is left out.
    fn body(&self) -> Value {
        let (kind, id) = self.target();
        let mut body = Map::new();
        body.insert("target".into(), json!({"type": kind, "id": id}));
        body.insert("rating".into(), json!(rating(self.positive)));
        if !self.results.is_empty() {
            let results: Vec<Value> = self
                .results
                .iter()
                .map(|r| json!({"id": r.id, "rating": rating(r.positive)}))
                .collect();
            body.insert("results".into(), Value::Array(results));
        }
        if let Some(comment) = self.comment.as_deref().filter(|c| !c.trim().is_empty()) {
            body.insert("comment".into(), json!(comment));
        }
        Value::Object(body)
    }
}

/// The CLI's next step for a monitor or delivery the caller doesn't own.
const TARGET_NOT_FOUND_HINT: &str = "Check the id: `keenable monitors list` lists your monitors, and `keenable monitors deliveries <ID>` a monitor's deliveries.";

/// The CLI's hint for a 404 `feedback_target_not_found`: the monitors
/// commands only for a monitor or delivery target. A search, fetch or
/// session id has no CLI command that lists it, so the server's `fix`
/// (which names the id shapes and how long they are kept) stays the hint.
fn target_not_found_hint(e: &ApiError, kind: &str) -> Option<&'static str> {
    (e.code.as_deref() == Some("feedback_target_not_found")
        && matches!(kind, "monitor" | "delivery"))
    .then_some(TARGET_NOT_FOUND_HINT)
}

/// The key to send: the override, else the one stored for this API base,
/// else none (keyless). A config that can't be read is an error, never
/// "no key": the feedback must not go out anonymously by accident.
fn resolve_key(override_key: Option<String>) -> Result<Option<String>, Box<ApiError>> {
    if override_key.is_some() {
        return Ok(override_key);
    }
    if config::home_dir().is_none() {
        return Err(Box::new(ApiError::no_home()));
    }
    let cfg = config::read_config_checked()
        .map_err(|(path, why)| Box::new(unreadable_config(&path, &why)))?;
    match config::stored_key_in(&cfg) {
        config::StoredKey::Usable(key) => Ok(Some(key)),
        config::StoredKey::None => Ok(None),
        config::StoredKey::OtherBase { saved_for } => {
            Err(Box::new(stored_key_not_used(&saved_for)))
        }
    }
}

/// The `X-API-Key` header for `key`. A key that can't be sent as a header
/// (a line break inside it) is an error: dropping the header would send
/// the feedback keyless.
fn key_header(key: Option<&str>) -> Result<Option<HeaderValue>, Box<ApiError>> {
    match key {
        None => Ok(None),
        Some(key) => api_key_header(key)
            .map(Some)
            .ok_or_else(|| Box::new(unsendable_key())),
    }
}

fn unsendable_key() -> ApiError {
    ApiError {
        error: "Invalid API key".into(),
        message: Some(
            "The API key holds characters an HTTP header can't carry (such as a line break); nothing was sent.".into(),
        ),
        transport_hint: Some(
            "Check KEENABLE_API_KEY or the stored key (`keenable status`).".into(),
        ),
        ..Default::default()
    }
}

/// The feedback id of an accepted answer: a non-blank string `id`.
fn accepted_id(data: &Value) -> Option<&str> {
    data["id"].as_str().filter(|id| !id.trim().is_empty())
}

/// A success without a feedback id, with the status and request id it
/// came with.
fn missing_feedback_id(status: u16, request_id: Option<String>) -> ApiError {
    ApiError {
        status,
        request_id,
        error: "Unexpected answer from the API".into(),
        message: Some(format!(
            "POST {PATH} answered without a feedback id, so the feedback was not confirmed"
        )),
        transport_hint: Some("Check KEENABLE_API_URL: it must point at the Keenable API.".into()),
        ..Default::default()
    }
}

/// Send the feedback once; the answer and its feedback id.
async fn send(body: &Value, key: Option<HeaderValue>) -> Result<(Value, String), Box<ApiError>> {
    net::check_cert_file().map_err(|e| Box::new(ApiError::from(e)))?;
    let client = single_send_client(key).map_err(|e| Box::new(ApiError::from(e)))?;
    let answer = api::post_json(&client, PATH, body).await?;
    match accepted_id(&answer.data).map(str::to_string) {
        Some(id) => Ok((answer.data, id)),
        None => Err(Box::new(missing_feedback_id(
            answer.status,
            answer.request_id,
        ))),
    }
}

pub async fn feedback(args: FeedbackArgs, output: Output) {
    let key = resolve_key(key_override_or_exit(args.api_key.as_deref(), output))
        .unwrap_or_else(|e| handle_api_error((*e, false), output));
    let authenticated = key.is_some();
    let header = key_header(key.as_deref())
        .unwrap_or_else(|e| handle_api_error((*e, authenticated), output));
    match send(&args.body(), header).await {
        Ok((_, id)) if output.is_human() => {
            ui::header("keenable feedback");
            outln!("   Feedback sent: {}", ui::one_line(&id));
            eprintln!();
        }
        Ok((data, _)) => print_result(&data, output, Shape::Object),
        Err(mut e) => {
            if let Some(hint) = target_not_found_hint(&e, args.target().0) {
                e.command_hint = Some(hint.into());
            }
            handle_api_error((*e, authenticated), output)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct Cli {
        #[command(flatten)]
        args: FeedbackArgs,
    }

    fn parse(argv: &[&str]) -> Result<FeedbackArgs, clap::Error> {
        let mut all = vec!["feedback"];
        all.extend_from_slice(argv);
        Cli::try_parse_from(all).map(|c| c.args)
    }

    fn label(id: &str, positive: bool) -> ResultLabel {
        ResultLabel {
            id: id.into(),
            positive,
        }
    }

    #[test]
    fn the_monitors_hint_is_only_for_monitor_and_delivery_targets() {
        let not_found = ApiError {
            status: 404,
            code: Some("feedback_target_not_found".into()),
            fix: Some("Check target.id".into()),
            ..Default::default()
        };
        for kind in ["monitor", "delivery"] {
            assert_eq!(
                target_not_found_hint(&not_found, kind),
                Some(TARGET_NOT_FOUND_HINT)
            );
        }
        for kind in ["search", "fetch", "session"] {
            assert_eq!(target_not_found_hint(&not_found, kind), None, "{kind}");
            // Without a command hint, the server's fix is the hint.
            assert_eq!(not_found.hint(true).as_deref(), Some("Check target.id"));
        }
        let other = ApiError {
            status: 404,
            code: Some("not_found".into()),
            ..Default::default()
        };
        assert_eq!(target_not_found_hint(&other, "monitor"), None);
    }

    #[test]
    fn result_labels_parse() {
        assert_eq!(
            parse_result("srh_pawn-sip-vector-sad-agua-bower-low-kou.3:+"),
            Ok(label("srh_pawn-sip-vector-sad-agua-bower-low-kou.3", true))
        );
        assert_eq!(
            parse_result(" hit_0a1b2c3d4e5f6a7b : - "),
            Ok(label("hit_0a1b2c3d4e5f6a7b", false))
        );
        assert_eq!(parse_result("a:b:+"), Ok(label("a:b", true)));
        for bad in ["3", "3:", "3:x", "3:++", ":+", " :-", "", "id+"] {
            assert!(parse_result(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn search_feedback_body_has_target_rating_results_and_comment() {
        let args = parse(&[
            "--search",
            " srh_pawn-sip-vector-sad-agua-bower-low-kou ",
            "--negative",
            "--result",
            "srh_pawn-sip-vector-sad-agua-bower-low-kou.1:-",
            "--result",
            "srh_pawn-sip-vector-sad-agua-bower-low-kou.3:+",
            "--comment",
            "Asked for the last 7 days; #1 is from 2025.",
        ])
        .unwrap();
        assert_eq!(
            args.body(),
            json!({
                "target": {"type": "search", "id": "srh_pawn-sip-vector-sad-agua-bower-low-kou"},
                "rating": "negative",
                "results": [
                    {"id": "srh_pawn-sip-vector-sad-agua-bower-low-kou.1", "rating": "negative"},
                    {"id": "srh_pawn-sip-vector-sad-agua-bower-low-kou.3", "rating": "positive"}
                ],
                "comment": "Asked for the last 7 days; #1 is from 2025."
            })
        );
    }

    #[test]
    fn each_target_flag_names_its_type_and_optional_fields_are_left_out() {
        for kind in ["search", "fetch", "session", "monitor", "delivery"] {
            let flag = format!("--{kind}");
            let args = parse(&[flag.as_str(), "id_1", "--positive", "--comment", "  "]).unwrap();
            assert_eq!(
                args.body(),
                json!({"target": {"type": kind, "id": "id_1"}, "rating": "positive"}),
                "{kind}"
            );
        }
    }

    #[test]
    fn one_target_and_one_verdict_are_required() {
        use clap::error::ErrorKind;
        let kind = |argv: &[&str]| parse(argv).err().map(|e| e.kind());
        assert_eq!(
            kind(&["--positive"]),
            Some(ErrorKind::MissingRequiredArgument)
        );
        assert_eq!(
            kind(&["--search", "a"]),
            Some(ErrorKind::MissingRequiredArgument)
        );
        assert_eq!(
            kind(&["--search", "a", "--fetch", "b", "--positive"]),
            Some(ErrorKind::ArgumentConflict)
        );
        assert_eq!(
            kind(&["--search", "a", "--positive", "--negative"]),
            Some(ErrorKind::ArgumentConflict)
        );
        assert_eq!(
            kind(&["--search", " ", "--positive"]),
            Some(ErrorKind::ValueValidation)
        );
        assert_eq!(
            kind(&["--search", "a", "--positive", "--result", ":+"]),
            Some(ErrorKind::ValueValidation)
        );
    }

    #[test]
    fn a_key_that_cannot_be_a_header_is_refused_not_dropped() {
        assert!(matches!(key_header(None), Ok(None)));
        assert!(matches!(key_header(Some("keen_x")), Ok(Some(_))));
        let Err(err) = key_header(Some("keen_x\nkeen_y")) else {
            panic!("a key with a line break must be refused");
        };
        assert_eq!(err.error, "Invalid API key");
        assert!(!err.display().contains("keen_"), "{}", err.display());
    }

    #[test]
    fn only_a_non_blank_string_id_is_an_accepted_answer() {
        assert_eq!(accepted_id(&json!({"id": "fbk_a", "x": 1})), Some("fbk_a"));
        for bad in [
            json!({}),
            json!({"id": ""}),
            json!({"id": "  "}),
            json!({"id": 7}),
            json!(null),
        ] {
            assert_eq!(accepted_id(&bad), None, "{bad}");
        }
    }

    #[test]
    fn a_key_override_is_used_as_is() {
        assert_eq!(
            resolve_key(Some("keen_x".into())).ok().flatten().as_deref(),
            Some("keen_x")
        );
    }
}
