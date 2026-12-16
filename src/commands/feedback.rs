//! `keenable feedback`: tell Keenable whether a search, fetch, session,
//! monitor or delivery helped, and label single results by their id
//! (`POST /v1/feedback`). Works with or without a key.
//!
//! The API is the only validator: the CLI checks the shape of each flag,
//! never the ids, bounds or comment, so its rules can't drift from the API's.
//! The call goes straight to the API, never through the daemon, which only
//! knows search and fetch.

use clap::{ArgGroup, Args};
use serde_json::{Map, Value, json};

use crate::OutputArgs;
use crate::api::{self, ApiError, api_key_client, bare_client};
use crate::commands::search::{handle_api_error, key_override_or_exit, stored_key_not_used};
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

    /// API key (overrides stored key)
    #[arg(long = "api-key")]
    api_key: Option<String>,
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

/// The key to send: the override, else the one stored for this API base,
/// else none (keyless). Errors like search does without an override.
fn resolve_key(override_key: Option<String>) -> Result<Option<String>, Box<ApiError>> {
    if override_key.is_some() {
        return Ok(override_key);
    }
    if config::home_dir().is_none() {
        return Err(Box::new(ApiError::no_home()));
    }
    if let config::StoredKey::OtherBase { saved_for } = config::stored_key() {
        return Err(Box::new(stored_key_not_used(&saved_for)));
    }
    Ok(config::get_api_key())
}

async fn send(body: &Value, key: Option<&str>) -> Result<Value, Box<ApiError>> {
    net::check_cert_file().map_err(|e| Box::new(ApiError::from(e)))?;
    let client = match key {
        Some(key) => api_key_client(key),
        None => bare_client(),
    }
    .map_err(|e| Box::new(ApiError::from(e)))?;
    api::post_json(&client, PATH, body).await
}

pub async fn feedback(args: FeedbackArgs, output: Output) {
    let key = resolve_key(key_override_or_exit(args.api_key.as_deref(), output))
        .unwrap_or_else(|e| handle_api_error((*e, false), output));
    let authenticated = key.is_some();
    match send(&args.body(), key.as_deref()).await {
        Ok(data) if output.is_human() => {
            ui::header("keenable feedback");
            match data["id"].as_str() {
                Some(id) => outln!("   Feedback sent: {}", ui::one_line(id)),
                None => outln!("   Feedback sent."),
            }
            eprintln!();
        }
        Ok(data) => print_result(&data, output, Shape::Object),
        Err(mut e) => {
            if e.code.as_deref() == Some("feedback_target_not_found") {
                e.command_hint = Some(TARGET_NOT_FOUND_HINT.into());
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
    fn a_key_override_is_used_as_is() {
        assert_eq!(
            resolve_key(Some("keen_x".into())).ok().flatten().as_deref(),
            Some("keen_x")
        );
    }
}
