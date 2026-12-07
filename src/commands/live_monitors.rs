//! The v2 monitor resource and its delivery feed.
use clap::{ArgGroup, Args, Subcommand};
use reqwest::Method;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

use super::monitors::{self, Call, View};
use crate::{OutputArgs, output::Output};

#[derive(Args)]
pub struct LiveArgs {
    #[command(subcommand)]
    action: Action,
    #[command(flatten)]
    pub output: OutputArgs,
    #[arg(long, global = true)]
    pub(crate) api_key: Option<String>,
}

#[derive(Args, Default, Serialize)]
#[command(group(ArgGroup::new("schedule_kind").args(["every", "daily_at", "cron"])))]
struct Fields {
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..=100))]
    #[serde(skip_serializing_if = "Option::is_none")]
    max_matches: Option<u64>,
    #[arg(long, value_parser = ["all","notable","major"])]
    #[serde(skip_serializing_if = "Option::is_none")]
    importance: Option<String>,
    #[arg(long, value_parser = ["moderate","strict"])]
    #[serde(skip_serializing_if = "Option::is_none")]
    moderation: Option<String>,
    #[arg(long, value_parser = clap::value_parser!(u64).range(180..=10000))]
    #[serde(skip_serializing_if = "Option::is_none")]
    snippet_max_length: Option<u64>,
    #[arg(long = "exclude-domain", value_delimiter = ',')]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    exclude_domains: Vec<String>,
    #[arg(long, value_parser = monitors::parse_metadata)]
    #[serde(skip)]
    metadata: Vec<(String, String)>,
    #[arg(long)]
    #[serde(skip)]
    every: Option<String>,
    #[arg(long)]
    #[serde(skip)]
    daily_at: Option<String>,
    #[arg(long)]
    #[serde(skip)]
    cron: Option<String>,
    #[arg(long, requires = "schedule_kind", conflicts_with = "every")]
    #[serde(skip)]
    timezone: Option<String>,
    #[arg(long)]
    #[serde(skip)]
    webhook: Option<String>,
    #[arg(long = "event", value_delimiter = ',')]
    #[serde(skip)]
    events: Vec<String>,
    #[arg(long)]
    #[serde(skip)]
    webhook_authorization: Option<String>,
}

impl Fields {
    fn body(self) -> Value {
        let mut body = serde_json::to_value(&self).expect("serializable fields");
        for (key, value) in [
            ("every", self.every),
            ("daily_at", self.daily_at),
            ("cron", self.cron),
        ] {
            if let Some(value) = value {
                body["schedule"][key] = json!(value);
                if let Some(tz) = &self.timezone {
                    body["schedule"]["timezone"] = json!(tz);
                }
            }
        }
        if let Some(url) = self.webhook {
            body["webhook"]["url"] = json!(url);
        }
        if let Some(auth) = self.webhook_authorization {
            body["webhook"]["authorization"] = json!(auth);
        }
        if !self.events.is_empty() {
            body["webhook"]["events"] = json!(self.events);
        }
        if !self.metadata.is_empty() {
            body["metadata"] = json!(self.metadata.into_iter().collect::<BTreeMap<_, _>>());
        }
        body
    }
}

#[derive(Subcommand)]
enum Action {
    /// Start watching a topic.
    #[command(group(ArgGroup::new("topic").required(true).args(["query", "positional_query"])))]
    Create {
        #[arg(long)]
        query: Option<String>,
        #[arg(value_name = "TOPIC")]
        positional_query: Option<String>,
        #[command(flatten)]
        fields: Fields,
        #[arg(long)]
        idempotency_key: Option<String>,
    },
    /// List active, paused or restorable monitors.
    List {
        #[arg(long, value_parser=["active","paused","deleted"])]
        status: Option<String>,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        cursor: Option<String>,
        #[arg(long, value_parser=clap::value_parser!(u64).range(1..=100))]
        limit: Option<u64>,
        #[arg(long, value_parser=monitors::parse_metadata)]
        metadata: Vec<(String, String)>,
    },
    Get {
        id: String,
    },
    Update {
        id: String,
        #[arg(long)]
        query: Option<String>,
        #[command(flatten)]
        fields: Fields,
        #[arg(long, conflicts_with = "schedule_kind")]
        no_schedule: bool,
        #[arg(long, conflicts_with_all=["webhook","webhook_authorization","events"])]
        no_webhook: bool,
    },
    Pause {
        id: String,
    },
    Resume {
        id: String,
    },
    Trigger {
        id: String,
    },
    /// Read deliveries in ascending ID order.
    Deliveries {
        id: String,
        #[arg(long)]
        after: Option<u64>,
        #[arg(long, value_parser=clap::value_parser!(u64).range(1..=100))]
        limit: Option<u64>,
    },
    /// Delete a monitor. It can be restored within 30 days.
    Delete {
        id: String,
        #[arg(short, long)]
        yes: bool,
    },
    Restore {
        id: String,
    },
}

const ROOT: &str = "/v2/monitors";

fn one(method: Method, id: &str, suffix: &str) -> Call {
    Call::new(method, format!("{ROOT}/{}{suffix}", monitors::segment(id)))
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
                let mut body = fields.body();
                body["query"] = json!(query.or(positional_query).expect("clap requires a topic"));
                call.body = Some(body);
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
                view = View::LiveList;
                let mut call = Call::new(Method::GET, ROOT.into())
                    .param("status", status)
                    .param("name", name)
                    .param("cursor", cursor)
                    .param("limit", limit);
                for (k, v) in metadata {
                    call.query.push((format!("metadata[{k}]"), v));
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
                let mut body = fields.body();
                if let Some(q) = query {
                    body["query"] = json!(q);
                }
                if no_schedule {
                    body["schedule"] = Value::Null;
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
            Action::Restore { id } => one(Method::POST, &id, "/restore"),
            Action::Deliveries { id, after, limit } => {
                view = View::LiveList;
                one(Method::GET, &id, "/deliveries")
                    .param("after", after)
                    .param("limit", limit)
            }
            Action::Delete { id, yes } => {
                monitors::delete_live(&id, yes, output, key).await;
                return;
            }
        };
        monitors::run(call, view, output, key).await;
    }
}

fn status(id: &str, value: &str) -> Call {
    let mut call = one(Method::PATCH, id, "");
    call.body = Some(json!({"status":value}));
    call
}
