//! The v2 monitor resource and its delivery feed.
use clap::{ArgGroup, Args, Subcommand};
use reqwest::Method;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

use super::monitors::{self, Call, View};
use crate::{OutputArgs, output::Output};

#[derive(Args)]
pub struct LiveArgs {
    #[command(subcommand)]
    action: Action,
    #[command(flatten)]
    pub output: OutputArgs,
    /// API key (overrides stored key)
    #[arg(long, global = true)]
    pub(crate) api_key: Option<String>,
}

const EVENTS: [&str; 7] = [
    "monitor.delivered",
    "monitor.created",
    "monitor.updated",
    "monitor.deleted",
    "monitor.restored",
    "monitor.paused",
    "monitor.resumed",
];

/// `--snippet-max-length`: a number from 180 to 10000, or `default` for
/// `null` (the snippet step's own length).
fn parse_snippet_max_length(raw: &str) -> Result<Value, String> {
    if raw.trim().eq_ignore_ascii_case("default") {
        return Ok(Value::Null);
    }
    match raw.trim().parse::<u64>() {
        Ok(n) if (180..=10_000).contains(&n) => Ok(json!(n)),
        _ => Err(format!(
            "expected a whole number from 180 to 10000, or `default`, got {raw:?}"
        )),
    }
}

/// `--max-results`: a number from 1, or `unlimited` for `null` (no limit).
fn parse_max_results(raw: &str) -> Result<Value, String> {
    if raw.trim().eq_ignore_ascii_case("unlimited") {
        return Ok(Value::Null);
    }
    match raw.trim().parse::<u64>() {
        Ok(n) if n >= 1 => Ok(json!(n)),
        _ => Err(format!(
            "expected a whole number from 1, or `unlimited`, got {raw:?}"
        )),
    }
}

fn header_pair(raw: &str, delimiter: char) -> Option<(&str, &str)> {
    let (name, value) = raw.split_once(delimiter)?;
    let name = name.trim();
    http::header::HeaderName::from_bytes(name.as_bytes()).ok()?;
    Some((name, value.trim()))
}

#[derive(Args, Default)]
#[command(group(ArgGroup::new("schedule_kind").args(["interval", "cron", "live"])))]
struct Fields {
    /// Live Monitor: deliver each result as soon as it is found (schedule: "live")
    #[arg(long)]
    live: bool,
    /// Display name (create defaults to the query)
    #[arg(long)]
    name: Option<String>,
    /// What the results are for, in one to three sentences; the judge reads it (search.objective)
    #[arg(long)]
    objective: Option<String>,
    /// Never pages of these hosts and their subdomains (search.exclude_domains; comma-separated, repeatable)
    #[arg(long = "exclude-domain", value_name = "DOMAIN", value_delimiter = ',')]
    exclude_domains: Vec<String>,
    /// Content moderation level (search.moderation; default moderate)
    #[arg(long, value_parser = ["moderate", "strict"])]
    moderation: Option<String>,
    /// The most results one delivery carries: a number from 1, or `unlimited` (server default 10)
    #[arg(long, value_name = "N|unlimited", value_parser = parse_max_results)]
    max_results: Option<Value>,
    /// The longest snippet of a result, in characters: 180 to 10000, or `default` (server default)
    #[arg(long, value_name = "N|default", value_parser = parse_snippet_max_length)]
    snippet_max_length: Option<Value>,
    /// Group repeated reports of the same news item (true or false)
    #[arg(long, action = clap::ArgAction::Set)]
    deduplicate: Option<bool>,
    /// Deliver only results of this importance or higher (default regular)
    #[arg(long, value_parser = ["regular", "notable", "major"])]
    min_importance: Option<String>,
    /// Your own tag, key=value (repeatable, up to 50)
    #[arg(long, value_name = "KEY=VALUE", value_parser = monitors::parse_metadata)]
    metadata: Vec<(String, String)>,
    /// A delivery every N, counted from the last one: one unit, m, h, d or w (90m, 6h, 1d), from 5m
    #[arg(long)]
    interval: Option<String>,
    /// Deliveries on a 5-field cron schedule ("0 8 * * *"), at least 5 minutes apart
    #[arg(long)]
    cron: Option<String>,
    /// IANA time zone for --cron (default UTC)
    #[arg(long, requires = "cron")]
    timezone: Option<String>,
    /// Send deliveries to this public https URL
    #[arg(long)]
    webhook: Option<String>,
    /// Webhook events to send (comma-separated, repeatable; default monitor.delivered)
    #[arg(long = "event", value_name = "EVENT", value_delimiter = ',', requires = "webhook", value_parser = EVENTS)]
    events: Vec<String>,
    /// Header sent with every webhook event, "Name: value" (repeatable, up to 10)
    #[arg(
        long = "webhook-header",
        value_name = "NAME: VALUE",
        requires = "webhook"
    )]
    webhook_headers: Vec<String>,
    /// Extra webhook header from an environment variable, e.g. Authorization=HOOK_AUTH
    #[arg(
        long = "webhook-header-env",
        value_name = "HEADER=VARIABLE",
        requires = "webhook"
    )]
    webhook_header_env: Vec<String>,
}

impl Fields {
    /// Build the request from supplied fields, including individual search settings.
    fn body(self, query: Option<String>) -> Value {
        let mut body = Map::new();
        if let Some(name) = self.name {
            body.insert("name".into(), json!(name));
        }
        let mut search = Map::new();
        if let Some(query) = query {
            search.insert("query".into(), json!(query));
        }
        if let Some(objective) = self.objective {
            search.insert("objective".into(), json!(objective));
        }
        if !self.exclude_domains.is_empty() {
            search.insert("exclude_domains".into(), json!(self.exclude_domains));
        }
        if let Some(moderation) = self.moderation {
            search.insert("moderation".into(), json!(moderation));
        }
        if !search.is_empty() {
            body.insert("search".into(), Value::Object(search));
        }
        if let Some(enabled) = self.deduplicate {
            body.insert("deduplicate".into(), json!(enabled));
        }
        if let Some(max) = self.max_results {
            body.insert("max_results".into(), max);
        }
        if let Some(length) = self.snippet_max_length {
            body.insert("snippet_max_length".into(), length);
        }
        if let Some(level) = self.min_importance {
            body.insert("min_importance".into(), json!(level));
        }
        if !self.metadata.is_empty() {
            let meta: BTreeMap<_, _> = self.metadata.into_iter().collect();
            body.insert("metadata".into(), json!(meta));
        }
        if self.live {
            body.insert("schedule".into(), json!("live"));
        } else if let Some(interval) = self.interval {
            body.insert("schedule".into(), json!({"interval": interval}));
        } else if let Some(cron) = self.cron {
            let mut schedule = json!({"cron": cron});
            if let Some(tz) = self.timezone {
                schedule["timezone"] = json!(tz);
            }
            body.insert("schedule".into(), schedule);
        }
        if let Some(url) = self.webhook {
            let mut webhook = json!({"url": url});
            if !self.events.is_empty() {
                webhook["events"] = json!(self.events);
            }
            let mut headers = BTreeMap::new();
            for raw in self.webhook_headers {
                let (name, value) = header_pair(&raw, ':').unwrap_or_else(|| {
                    crate::exit_usage_error(
                        &["monitors"],
                        clap::error::ErrorKind::InvalidValue,
                        "--webhook-header expects Name: value",
                    )
                });
                headers.insert(name.to_owned(), value.to_owned());
            }
            for binding in self.webhook_header_env {
                let (name, var) = header_pair(&binding, '=').unwrap_or_else(|| {
                    crate::exit_usage_error(
                        &["monitors"],
                        clap::error::ErrorKind::InvalidValue,
                        "--webhook-header-env expects HEADER=VARIABLE",
                    )
                });
                let value = std::env::var(var)
                    .ok()
                    .filter(|v| !v.is_empty())
                    .unwrap_or_else(|| {
                        crate::exit_usage_error(
                            &["monitors"],
                            clap::error::ErrorKind::InvalidValue,
                            "the webhook header environment variable is unset or empty",
                        )
                    });
                headers.insert(name.to_owned(), value);
            }
            if !headers.is_empty() {
                webhook["headers"] = json!(headers);
            }
            body.insert("webhook".into(), webhook);
        }
        Value::Object(body)
    }
}

#[derive(Subcommand)]
enum Action {
    /// Start watching a topic; the first delivery comes at once
    #[command(
        group(ArgGroup::new("topic").required(true).args(["query", "positional_query"])),
        after_help = "--live makes a Live Monitor: each result is delivered as soon as it is found. Without --live,\n--interval or --cron, a delivery comes every 10 minutes. On a schedule, a delivery comes at every\nscheduled time, also an empty one (free). Only a delivery with results is paid. --webhook prints\nwebhook.secret once: store it to check signatures.\n\nExamples:\n  keenable monitors create \"OpenSSL CVEs\" --live                           Live: each result as soon as found\n  keenable monitors create \"EU AI Act enforcement\"                         A delivery every 10 minutes\n  keenable monitors create \"chip plant openings\" --min-importance notable --max-results 5\n  keenable monitors create \"Series A rounds in robotics\" --objective 'Only rounds over $10M'\n  keenable monitors create \"CVE in OpenSSL\" --interval 6h                  A delivery every 6 hours\n  keenable monitors create \"rate decisions\" --cron \"0 8 * * 1-5\" --timezone Europe/London\n  keenable monitors create \"OpenSSL CVEs\" --webhook https://example.com/hook --webhook-header \"Authorization: Bearer $TOKEN\"\n  keenable monitors create \"LLM releases\" --idempotency-key llm-1 -p   Safe to retry; readable output\n\nNext: keenable monitors deliveries <ID>"
    )]
    Create {
        /// What to watch, in plain words (search.query)
        #[arg(long)]
        query: Option<String>,
        /// The same as --query
        #[arg(value_name = "TOPIC")]
        positional_query: Option<String>,
        #[command(flatten)]
        fields: Fields,
        /// Within 24 hours, a retry with the same key and body returns the same monitor
        #[arg(long)]
        idempotency_key: Option<String>,
    },
    /// List monitors, newest first; use --status deleted to list restorable monitors
    #[command(
        after_help = "Examples:\n  keenable monitors list                          YAML (for agents)\n  keenable monitors list -p                       Readable output\n  keenable monitors list --status paused --json   Paused ones as compact JSON\n  keenable monitors list --fields id,name,status  Only these keys of each monitor\n  keenable monitors list --metadata team=research Only monitors with this tag\n\nMore pages: pass next_cursor as --cursor. Use --status deleted to list monitors you can restore."
    )]
    List {
        /// Only monitors with this status
        #[arg(long, value_parser=["active","paused","deleted"])]
        status: Option<String>,
        /// Only monitors with this name
        #[arg(long)]
        name: Option<String>,
        /// The next_cursor of the previous page
        #[arg(long)]
        cursor: Option<String>,
        /// Monitors per page, 1 to 100 (default 50)
        #[arg(long, value_parser=clap::value_parser!(u64).range(1..=100))]
        limit: Option<u64>,
        /// Only monitors with this tag, key=value (repeatable)
        #[arg(long, value_name = "KEY=VALUE", value_parser=monitors::parse_metadata)]
        metadata: Vec<(String, String)>,
    },
    /// Show one monitor
    #[command(
        after_help = "Examples:\n  keenable monitors get mon_123\n  keenable monitors get mon_123 -p"
    )]
    Get {
        /// The monitor id (mon_...)
        id: String,
    },
    /// Change a monitor; only the flags given are sent
    #[command(
        override_usage = "keenable monitors update <ID> <OPTIONS>...",
        group(ArgGroup::new("change").required(true).multiple(true).args([
            "query", "name", "objective", "exclude_domains", "moderation", "max_results",
            "snippet_max_length", "min_importance", "deduplicate", "metadata", "interval", "cron", "live", "webhook",
            "no_schedule", "no_webhook",
        ])),
        after_help = "Each search setting can change on its own. Omitted settings are kept. For webhooks, --event and\n--webhook-header need --webhook. A new webhook prints its secret once.\n\nExamples:\n  keenable monitors update mon_123 --interval 1d                     A delivery a day\n  keenable monitors update mon_123 --live                            Each result as soon as found\n  keenable monitors update mon_123 --max-results unlimited           Every result found\n  keenable monitors update mon_123 --query \"OpenSSL CVEs\" --objective \"Only critical ones\"\n  keenable monitors update mon_123 --no-webhook                      Read with `deliveries` instead"
    )]
    Update {
        /// The monitor id (mon_...)
        id: String,
        /// A new topic to watch (search.query); other search settings are kept
        #[arg(long)]
        query: Option<String>,
        #[command(flatten)]
        fields: Fields,
        /// Deprecated: the same as --live
        #[arg(long, hide = true, conflicts_with = "schedule_kind")]
        no_schedule: bool,
        /// Remove the webhook and its secret (webhook: null)
        #[arg(long, conflicts_with_all=["webhook","webhook_headers","webhook_header_env","events"])]
        no_webhook: bool,
    },
    /// Pause a monitor (status: paused)
    #[command(
        after_help = "Examples:\n  keenable monitors pause mon_123\n\nNext: keenable monitors resume mon_123"
    )]
    Pause {
        /// The monitor id (mon_...)
        id: String,
    },
    /// Resume a paused monitor (status: active)
    #[command(after_help = "Examples:\n  keenable monitors resume mon_123")]
    Resume {
        /// The monitor id (mon_...)
        id: String,
    },
    /// Run a monitor now; the run always makes a delivery, an empty one free
    #[command(
        after_help = "Examples:\n  keenable monitors trigger mon_123\n\nNext: keenable monitors deliveries mon_123"
    )]
    Trigger {
        /// The monitor id (mon_...)
        id: String,
    },
    /// Read deliveries of the last 10 days, oldest first
    #[command(
        after_help = "Each delivery has its results, most important first. Pass the last delivery's id as --after to\nread on.\n\nExamples:\n  keenable monitors deliveries mon_123                         YAML (for agents)\n  keenable monitors deliveries mon_123 -p                      Readable output\n  keenable monitors deliveries mon_123 --after dlv_42 --json   The ones after delivery dlv_42\n  keenable monitors deliveries mon_123 --jq '.data[].results[].url'   One URL per line"
    )]
    Deliveries {
        /// The monitor id (mon_...)
        id: String,
        /// Only deliveries with an id greater than this one
        #[arg(long)]
        after: Option<String>,
        /// Deliveries per page, 1 to 100 (default 50)
        #[arg(long, value_parser=clap::value_parser!(u64).range(1..=100))]
        limit: Option<u64>,
    },
    /// Read more results within one delivery using its next_cursor
    #[command(
        after_help = "A delivery with more results than one page carries next_cursor. Pass it as --cursor, and repeat\nwith each answer's next_cursor until there is none.\n\nExamples:\n  keenable monitors delivery-page mon_123 dlv_42 --cursor CURSOR          YAML (for agents)\n  keenable monitors delivery-page mon_123 dlv_42 --cursor CURSOR -p       Readable output\n\nNext: keenable monitors deliveries mon_123 --after dlv_42"
    )]
    DeliveryPage {
        /// The monitor id (mon_...)
        id: String,
        /// The delivery id (dlv_...), from `keenable monitors deliveries`
        delivery_id: String,
        /// The delivery's next_cursor, or the next_cursor of the previous page
        #[arg(long)]
        cursor: String,
    },
    /// Delete a monitor. It can be restored within 30 days
    #[command(
        after_help = "Asks first, naming the monitor. Without a terminal it refuses unless --yes is on the command\nline; KEENABLE_YES does not apply. Agents: confirm with the user before passing --yes.\n\nExamples:\n  keenable monitors delete mon_123\n  keenable monitors delete mon_123 --yes\n\nUndo within 30 days: keenable monitors restore mon_123"
    )]
    Delete {
        /// The monitor id (mon_...)
        id: String,
        /// Delete without asking
        #[arg(short, long)]
        yes: bool,
    },
    /// Restore a monitor deleted in the last 30 days
    #[command(after_help = "Examples:\n  keenable monitors restore mon_123")]
    Restore {
        /// The monitor id (mon_...)
        id: String,
    },
}

const ROOT: &str = "/v2/monitors";

fn one(method: Method, id: &str, suffix: &str) -> Call {
    Call::new(method, format!("{ROOT}/{}{suffix}", monitors::segment(id))).on_monitor(id)
}

/// One `list` filter: its query parameter and the `--flag=value` that
/// asks for it again.
struct Filter {
    param: String,
    value: String,
    flag: &'static str,
    arg: String,
}

/// The list filters as given, in one place for the request and the hint.
fn list_filters(
    status: Option<String>,
    name: Option<String>,
    limit: Option<u64>,
    metadata: Vec<(String, String)>,
) -> Vec<Filter> {
    let one = |param: &str, flag, value: String| Filter {
        param: param.into(),
        arg: value.clone(),
        value,
        flag,
    };
    let mut filters = Vec::new();
    filters.extend(status.map(|v| one("status", "status", v)));
    filters.extend(name.map(|v| one("name", "name", v)));
    filters.extend(limit.map(|v| one("limit", "limit", v.to_string())));
    for (k, v) in metadata {
        filters.push(Filter {
            param: format!("metadata[{k}]"),
            arg: format!("{k}={v}"),
            value: v,
            flag: "metadata",
        });
    }
    filters
}

/// Variables that pick the key, the API or the stored config. A one-shot
/// `VAR=… keenable …` can't be told from an exported one, so a printed
/// command could page another organization's list.
const ACCOUNT_ENV: [&str; 3] = [
    "KEENABLE_API_KEY",
    crate::constants::API_URL_ENV,
    "KEENABLE_HOME",
];

fn account_overridden(api_key_flag: bool) -> bool {
    api_key_flag
        || ACCOUNT_ENV
            .iter()
            .any(|var| std::env::var_os(var).is_some_and(|v| !v.is_empty()))
}

/// `keenable monitors list` with these filters, for the next-page hint;
/// None when the account was overridden or a value isn't `paste_safe`.
fn list_command(filters: &[Filter], overridden: bool) -> Option<String> {
    if overridden || !filters.iter().all(|f| monitors::paste_safe(&f.arg)) {
        return None;
    }
    let mut command = String::from("keenable monitors list");
    for f in filters {
        command.push_str(&format!(" --{}={}", f.flag, f.arg));
    }
    Some(command)
}

impl LiveArgs {
    pub async fn execute(self, output: Output) {
        let key = self.api_key.as_deref();
        let mut view = View::Plain;
        let call = match self.action {
            Action::Create {
                query,
                positional_query,
                fields,
                idempotency_key,
            } => {
                let mut call = Call::new(Method::POST, ROOT.into());
                call.body = Some(fields.body(Some(
                    query.or(positional_query).expect("clap requires a topic"),
                )));
                call.idempotency_key = idempotency_key;
                call
            }
            Action::List {
                status,
                name,
                cursor,
                limit,
                metadata,
            } => {
                view = View::List;
                let filters = list_filters(status, name, limit, metadata);
                let mut call = Call::new(Method::GET, ROOT.into()).param("cursor", cursor);
                call.next_page = list_command(&filters, account_overridden(key.is_some()));
                for f in filters {
                    call.query.push((f.param, f.value));
                }
                call
            }
            Action::Get { id } => one(Method::GET, &id, ""),
            Action::Update {
                id,
                query,
                fields,
                no_schedule,
                no_webhook,
            } => {
                let mut call = one(Method::PATCH, &id, "");
                let mut body = fields.body(query);
                if no_schedule {
                    crate::ui::warning_line("--no-schedule is deprecated; use --live");
                    body["schedule"] = json!("live");
                }
                if no_webhook {
                    body["webhook"] = Value::Null;
                }
                call.body = Some(body);
                call
            }
            Action::Pause { id } => status(&id, "paused"),
            Action::Resume { id } => status(&id, "active"),
            Action::Trigger { id } => one(Method::POST, &id, "/trigger"),
            Action::Restore { id } => {
                let mut call = one(Method::POST, &id, "/restore");
                call.not_found_hint = Some(
                    "Only a monitor deleted in the last 30 days can be restored: `keenable monitors list --status deleted` lists them."
                        .into(),
                );
                call
            }
            Action::Deliveries { id, after, limit } => {
                view = View::DeliveryList;
                one(Method::GET, &id, "/deliveries")
                    .param("after", after)
                    .param("limit", limit)
            }
            Action::DeliveryPage {
                id,
                delivery_id,
                cursor,
            } => {
                let suffix = format!("/deliveries/{}", monitors::segment(&delivery_id));
                let mut call = one(Method::GET, &id, &suffix).param("cursor", Some(cursor));
                call.not_found_hint = Some(format!(
                    "Run `keenable monitors deliveries {}` to list its deliveries of the last 10 days, or `keenable monitors list` to see your monitors.",
                    monitors::printable_id(&id)
                ));
                call
            }
            Action::Delete { id, yes } => {
                monitors::delete(&id, yes, output, key).await;
                return;
            }
        };
        monitors::run(call, view, output, key).await;
    }
}

/// `monitors` flags that take a value, skipped when looking for the subcommand.
const VALUE_FLAGS: [&str; 3] = ["--fields", "--jq", "--api-key"];

/// The hint for `token`, the argument clap refused as an unknown subcommand
/// or flag, when it is a v1 subcommand or flag that `keenable monitors`
/// dropped in 0.13.0: the error kind and a message naming its v2 replacement
/// and where v1 monitors still live. Clap alone would say only "unrecognized". `argv` only tells which `monitors` subcommand
/// was given; clap decides what is a flag and what is a value.
/// Where existing v1 monitors stay reachable once the CLI has no v1 command.
const V1_REST: &str =
    "Existing v1 monitors stay reachable through the REST API at /v1/monitors until it is retired.";

pub fn moved_from_v1(argv: &[String], token: &str) -> Option<(clap::error::ErrorKind, String)> {
    use clap::error::ErrorKind;
    let args: Vec<&str> = argv
        .iter()
        .skip(1)
        .map(String::as_str)
        .take_while(|a| *a != "--")
        .collect();
    let at = args.iter().position(|a| !a.starts_with('-'))?;
    if args[at] != "monitors" {
        return None;
    }
    let rest = &args[at + 1..];
    let mut i = 0;
    while i < rest.len() && rest[i].starts_with('-') {
        i += if VALUE_FLAGS.contains(&rest[i]) { 2 } else { 1 };
    }
    let sub = *rest.get(i)?;
    let flag = token.split('=').next().unwrap_or(token);
    // A flag hint only for an option given before `--`: after it, clap
    // refuses the same spelling as an extra positional argument.
    if flag != sub
        && !rest[i + 1..]
            .iter()
            .any(|a| a.split('=').next() == Some(flag))
    {
        return None;
    }
    let instead = match (sub, flag) {
        ("results" | "runs" | "run", _) if flag == sub => {
            "v2 monitors deliver their results in deliveries: run `keenable monitors deliveries <ID>`"
        }
        ("stats", "stats") => {
            "v2 has no stats command: `keenable monitors list` shows each monitor"
        }
        ("create" | "update", "--every") => "use --interval (one unit, from 5m: 90m, 6h, 1d)",
        ("create" | "update", "--once") => {
            "v2 has no one-time schedule (`keenable monitors trigger <ID>` adds one delivery now to a monitor \
             that keeps its schedule)"
        }
        ("create" | "update", "--include-domain") => "v2 monitors take only --exclude-domain",
        ("create" | "update", "--text") => {
            "v2 results carry a snippet; read a page in full with `keenable fetch <URL>`"
        }
        _ => return None,
    };
    Some(if flag == sub {
        (
            ErrorKind::InvalidSubcommand,
            format!(
                "`keenable monitors {sub}` was a v1 command (CLI 0.12 and earlier): {instead}. \
                 {V1_REST}"
            ),
        )
    } else {
        (
            ErrorKind::UnknownArgument,
            format!(
                "{flag} was a v1 flag of `keenable monitors {sub}` (CLI 0.12 and earlier): {instead}. \
                 {V1_REST}"
            ),
        )
    })
}

fn status(id: &str, value: &str) -> Call {
    let mut call = one(Method::PATCH, id, "");
    call.body = Some(json!({"status":value}));
    call
}

#[cfg(test)]
mod tests {
    use super::{Action, list_command, list_filters, moved_from_v1};

    /// The list flags of a parsed `keenable monitors list ...` command line.
    type ListFlags = (
        Option<String>,
        Option<String>,
        Option<String>,
        Option<u64>,
        Vec<(String, String)>,
    );

    fn parse_list(line: &str) -> ListFlags {
        use clap::Parser;
        let cli = crate::Cli::try_parse_from(line.split(' ')).unwrap();
        let crate::Commands::LiveMonitors(args) = cli.command else {
            panic!("{line}")
        };
        let Action::List {
            status,
            name,
            cursor,
            limit,
            metadata,
        } = args.action
        else {
            panic!("{line}")
        };
        (status, name, cursor, limit, metadata)
    }

    #[test]
    fn the_next_page_command_asks_for_the_same_filters_and_the_new_cursor() {
        let first = "keenable monitors list --limit 1 --name=-draft --status active --metadata team=research --cursor=cur_2 -p";
        let (status, name, cursor, limit, metadata) = parse_list(first);
        assert_eq!(cursor.as_deref(), Some("cur_2"));
        let filters = list_filters(status.clone(), name.clone(), limit, metadata.clone());
        let command = list_command(&filters, false).unwrap();
        let next = parse_list(&format!("{command} --cursor=-cur_3 -p"));
        assert_eq!(next, (status, name, Some("-cur_3".into()), limit, metadata));
        // An account override or a value that isn't paste-safe: no command.
        assert!(list_command(&filters, true).is_none());
        for name in ["EU  AI", "/draft", "~x"] {
            let filters = list_filters(None, Some(name.into()), None, Vec::new());
            assert!(list_command(&filters, false).is_none(), "{name}");
        }
    }

    use clap::error::ErrorKind;

    fn check(args: &[&str], token: &str) -> Option<(ErrorKind, String)> {
        let argv: Vec<String> = std::iter::once("keenable")
            .chain(args.iter().copied())
            .map(String::from)
            .collect();
        moved_from_v1(&argv, token)
    }

    #[test]
    fn v1_subcommands_name_their_replacement() {
        for sub in ["results", "runs", "run", "stats"] {
            let (kind, message) = check(&["monitors", sub, "mon_1"], sub).expect(sub);
            assert_eq!(kind, ErrorKind::InvalidSubcommand);
            assert!(
                message.contains(&format!("keenable monitors {sub}")),
                "{message}"
            );
            assert!(message.contains("/v1/monitors"), "{message}");
            assert!(!message.contains("monitors-v1"), "{message}");
        }
        let (_, message) = check(
            &["-v", "monitors", "--fields", "id", "results", "m"],
            "results",
        )
        .unwrap();
        assert!(
            message.contains("keenable monitors deliveries <ID>"),
            "{message}"
        );
    }

    #[test]
    fn v1_flags_name_their_replacement() {
        let (kind, message) =
            check(&["monitors", "create", "q", "--every", "1d"], "--every").unwrap();
        assert_eq!(kind, ErrorKind::UnknownArgument);
        assert!(message.contains("--interval"), "{message}");
        assert!(message.contains("/v1/monitors"), "{message}");
        for flag in ["--once=now", "--include-domain", "--text"] {
            let (_, message) = check(&["monitors", "update", "m", flag], flag).expect(flag);
            assert!(message.contains("keenable monitors update"), "{message}");
            assert!(!message.contains("monitors-v1"), "{message}");
        }
        let (_, message) = check(&["monitors", "create", "q", "--once", "2h"], "--once").unwrap();
        assert!(message.contains("no one-time schedule"), "{message}");
    }

    #[test]
    fn other_tokens_and_commands_pass() {
        // Only the token clap refused counts.
        assert!(check(&["monitors", "create", "q", "--bogus"], "--bogus").is_none());
        assert!(check(&["monitors", "list", "--every"], "--every").is_none());
        assert!(check(&["monitors", "deliveries", "results"], "results").is_none());
        assert!(check(&["monitors-v1", "results", "m"], "results").is_none());
        assert!(check(&["search", "monitors", "results"], "results").is_none());
        assert!(check(&["monitors", "--jq", "results", "list"], "results").is_none());
        assert!(check(&["monitors", "create", "q", "--", "--text"], "--text").is_none());
    }
}
