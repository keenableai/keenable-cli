//! `keenable search --batch` and `search --jsonl`: one search per query, run
//! with bounded concurrency, printed as JSON Lines (one compact JSON object
//! per query, in input order) or, with `-p`, each query's results under its
//! own label.

use std::sync::Arc;

use colored::Colorize;
use serde_json::{Map, Value, json};
use tokio::sync::Semaphore;

use super::search::{
    Failure, SearchFilters, SearchOptions, batch_balance_line, build_search_body,
    dominant_exit_code, execute_retrying, fold_description_into_snippet, key_override_or_exit,
    print_error_hints, print_search_results, resolve_mode, response_warning, response_warnings,
};
use crate::api::ApiError;
use crate::daemon::{self, DaemonRequest};
use crate::filter::Shape;
use crate::output::{Output, print_result_line, warn_missing_fields};
use crate::{config, net, ui};

/// Most searches in flight at once. The API's rate limit is per second (10
/// by default, keyed or keyless), and the hosted MCP server asks agents for
/// at most 5 calls at once; a 429 is retried after its `Retry-After` like any
/// other search (`--retries`).
pub const MAX_IN_FLIGHT: usize = 4;

/// Run `queries` (at least one), each as its own search, and print one result
/// per query in input order. Exits non-zero only when every query failed,
/// with the exit code most failures share (as a multi-URL fetch does).
pub async fn search_batch(
    queries: Vec<String>,
    mode: Option<&str>,
    filters: SearchFilters,
    options: SearchOptions,
    output: Output,
    api_key: Option<&str>,
) {
    let (effective_mode, ignored_flag) = resolve_mode(mode);
    if let Some(warning) = ignored_flag {
        if output.is_human() {
            ui::warning(&warning);
        } else {
            ui::warning_line(&warning);
        }
    }
    let api_key = key_override_or_exit(api_key, output);
    warm_up_daemon(api_key.as_deref());

    let timeout = crate::retry::policy().timeout.as_secs();
    let permits = Arc::new(Semaphore::new(MAX_IN_FLIGHT));
    let tasks: Vec<_> = queries
        .iter()
        .map(|query| {
            let req = DaemonRequest {
                command: "search".to_string(),
                body: Some(build_search_body(
                    query,
                    effective_mode.as_deref(),
                    &filters,
                    &options,
                )),
                timeout_secs: Some(timeout),
                ..Default::default()
            };
            let label = format!("\"{}\"", ui::one_line(query));
            let api_key = api_key.clone();
            let permits = permits.clone();
            tokio::spawn(async move {
                // The semaphore is fair: queries start in input order.
                let _permit = permits.acquire_owned().await.expect("never closed");
                execute_retrying(&req, api_key.as_deref(), output, Some(&label)).await
            })
        })
        .collect();

    let total = queries.len();
    if output.is_human() {
        ui::header(&format!(
            "keenable search --batch ({total} {})",
            plural(total)
        ));
    }
    let mut successes = Vec::new();
    let mut errors = Vec::new();
    // Await in input order: each result is printed as soon as it and every
    // one before it are in.
    let mut tasks = tasks.into_iter();
    for (i, query) in queries.iter().enumerate() {
        if ui::stdout_closed() {
            // The reader went away (`| head -1`): send no more searches,
            // which would each be billed for output nobody reads.
            for task in tasks.by_ref() {
                task.abort();
            }
            break;
        }
        let task = tasks.next().expect("one task per query");
        let result = task.await.unwrap_or_else(|e| Err(join_failure(e)));
        match result {
            Ok(mut data) => {
                fold_description_into_snippet(&mut data);
                if output.is_human() {
                    print_pretty_success(i, total, query, &data);
                } else {
                    for warning in response_warnings(&data) {
                        ui::warning_line(&format!("\"{}\": {warning}", ui::one_line(query)));
                    }
                    print_result_line(&success_line(query, &data), output, Shape::Items("results"));
                }
                successes.push(data);
            }
            Err(failure) => {
                let (err, authenticated) = *failure;
                if output.is_human() {
                    print_pretty_failure(i, total, query, &err, authenticated);
                } else {
                    // Errors are never filtered by --fields / --jq.
                    crate::output::print_machine(&error_line(query, &err, authenticated), output);
                    ui::error_line(&format!(
                        "\"{}\": {}",
                        ui::one_line(query),
                        err.summary_line()
                    ));
                }
                errors.push(err);
            }
        }
    }

    if output.is_human() {
        if let Some(line) = batch_balance_line(&Value::Null, &successes) {
            ui::hint(&line);
            eprintln!();
        }
    } else {
        let items: Vec<Value> = successes
            .iter()
            .filter_map(|d| d["results"].as_array())
            .flatten()
            .cloned()
            .collect();
        warn_missing_fields(
            &json!({ "results": items }),
            output,
            Shape::Items("results"),
        );
    }
    if successes.is_empty() {
        if ui::stdout_closed() && errors.len() < total {
            // Stopped early: not every query ran, so don't say they all failed.
            std::process::exit(dominant_exit_code(&errors));
        }
        if output.is_human() {
            if total > 1 {
                ui::error(&format!("All {total} queries failed."));
                eprintln!();
            }
        } else if total > 1 {
            ui::error_line(&format!("all {total} queries failed"));
        }
        std::process::exit(dominant_exit_code(&errors));
    }
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "query" } else { "queries" }
}

/// Start the daemon once, before the searches run concurrently, so they
/// don't race to start one each. Only when `execute` would use it.
fn warm_up_daemon(api_key_override: Option<&str>) {
    let would_use = api_key_override.is_none()
        && !net::verbose()
        && config::home_dir().is_some()
        && matches!(
            config::stored_key(),
            config::StoredKey::None | config::StoredKey::Usable(_)
        )
        && net::check_cert_file().is_ok();
    if would_use {
        let _ = daemon::ensure_daemon();
    }
}

/// A search task that panicked or was cancelled (never expected).
fn join_failure(e: tokio::task::JoinError) -> Failure {
    let err = ApiError {
        error: "Search failed".into(),
        message: Some(e.to_string()),
        ..Default::default()
    };
    Box::new((err, false))
}

/// `{"query": <the query as sent>, ...the search response}`. The query
/// comes first; a `query` the response echoes is replaced by it, so every
/// line names its query exactly as it was given.
fn success_line(query: &str, data: &Value) -> Value {
    let mut line = Map::new();
    line.insert("query".into(), json!(query));
    if let Some(fields) = data.as_object() {
        for (key, value) in fields {
            if key != "query" {
                line.insert(key.clone(), value.clone());
            }
        }
    }
    Value::Object(line)
}

/// `{"query": ..., "error": {...}}`: the error object a single search
/// prints (`ApiError::to_machine_value`), under `error`.
fn error_line(query: &str, err: &ApiError, authenticated: bool) -> Value {
    json!({"query": query, "error": err.to_machine_value(authenticated)})
}

fn label(i: usize, total: usize, query: &str) {
    outln!(
        "   {} {}",
        format!("[{}/{}]", i + 1, total).dimmed(),
        format!("\"{}\"", ui::one_line(query)).bold()
    );
}

fn print_pretty_success(i: usize, total: usize, query: &str, data: &Value) {
    label(i, total, query);
    if let Some(warning) = response_warning(data) {
        ui::warning(&ui::printable(warning));
    }
    for warning in response_warnings(data) {
        ui::warning(&ui::printable(&warning));
    }
    print_search_results(data);
}

fn print_pretty_failure(i: usize, total: usize, query: &str, err: &ApiError, authenticated: bool) {
    label(i, total, query);
    // A short line on stdout too, so `-p > file` shows that this query
    // failed: the error code (or title) only; the details go to stderr.
    let what = err.code.as_deref().unwrap_or(&err.error);
    outln!("   failed ({})", ui::one_line(what));
    outln!();
    ui::error(&format!("\"{}\": {}", ui::one_line(query), err.display()));
    print_error_hints(err, authenticated);
    eprintln!();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_success_line_names_its_query_first() {
        let data = json!({"query": "echoed", "results": [{"url": "u"}], "usage": {"credits_remaining": 3}});
        let line = success_line("as sent", &data);
        assert_eq!(
            serde_json::to_string(&line).unwrap(),
            r#"{"query":"as sent","results":[{"url":"u"}],"usage":{"credits_remaining":3}}"#
        );
    }

    #[test]
    fn an_error_line_holds_the_machine_error() {
        let err = ApiError {
            status: 429,
            error: "Rate limited".into(),
            ..Default::default()
        };
        let line = error_line("q", &err, false);
        assert_eq!(line["query"], "q");
        assert_eq!(line["error"], err.to_machine_value(false));
        assert_eq!(line["error"]["error"], "Rate limited");
    }
}
