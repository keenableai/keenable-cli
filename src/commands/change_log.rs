//! `~/.keenable/changes.jsonl`: one JSON line for each client config file
//! that `configure-mcp` or `reset` rewrote, so a change to an AI client's
//! MCP servers or tool permissions (which an agent can make to its own
//! client) leaves a record outside that one run's stderr.
//!
//! A line: `{"unix_time", "command", "client", "file", "changes": [...]}`.
//! Each change is `{"op": "add" | "remove" | "set", "key": "permissions.deny",
//! "value"?, "previous"?}`. A whole-list or nested-object change is reported
//! per item, so `previous` / `value` say exactly what was there before.
//! MCP server entries are reported by name only (`mcpServers.keenable`),
//! never with their value: it can hold an API key. That holds when the
//! server map itself is missing or not an object (compared as an empty
//! map), and a file whose root isn't an object is a value-less `set`.

use serde_json::{Map, Value, json};
use std::collections::HashSet;
use std::io::Write;
use std::path::Path;

use crate::ui;

/// The log file, under `~/.keenable`.
const FILE_NAME: &str = "changes.jsonl";

/// What changed from `before` to `after`, as change records. Entries under
/// the top-level `servers_key` are reported by name only.
pub fn diff(before: &Value, after: &Value, servers_key: &str) -> Vec<Value> {
    let mut out = Vec::new();
    walk(
        &mut Vec::new(),
        Some(before),
        Some(after),
        servers_key,
        &mut out,
    );
    out
}

fn walk(
    path: &mut Vec<String>,
    before: Option<&Value>,
    after: Option<&Value>,
    servers_key: &str,
    out: &mut Vec<Value>,
) {
    if before == after {
        return;
    }
    let key = path.join(".");
    // A whole file that is (or becomes) something other than an object: say
    // it was replaced, never with its content (it can hold a server entry).
    if path.is_empty() && !(is_object(before) && is_object(after)) {
        out.push(json!({"op": "set", "key": ""}));
        return;
    }
    // The server map itself: compare it as maps, even when one side is
    // missing or not an object (configure repairs a `null` map), so only
    // entry names are reported, never a whole map with its keys.
    if path.len() == 1 && path[0] == servers_key {
        let empty = Map::new();
        let b = before.and_then(Value::as_object).unwrap_or(&empty);
        let a = after.and_then(Value::as_object).unwrap_or(&empty);
        if b == a {
            // Only the type changed (a null map became an empty one).
            out.push(json!({"op": "set", "key": key}));
        } else {
            walk_object(path, b, a, servers_key, out);
        }
        return;
    }
    // A server entry: its name, never its value (the API key header).
    if path.len() == 2 && path[0] == servers_key {
        let op = match (before, after) {
            (None, _) => "add",
            (_, None) => "remove",
            _ => "set",
        };
        out.push(json!({"op": op, "key": key}));
        return;
    }
    match (before, after) {
        (Some(Value::Object(b)), Some(Value::Object(a))) => {
            walk_object(path, b, a, servers_key, out)
        }
        (Some(Value::Array(b)), Some(Value::Array(a))) if all_strings(b) && all_strings(a) => {
            // Sets, so a long allow list doesn't make this quadratic.
            let in_b: HashSet<&str> = b.iter().filter_map(Value::as_str).collect();
            let in_a: HashSet<&str> = a.iter().filter_map(Value::as_str).collect();
            for item in b
                .iter()
                .filter(|v| !in_a.contains(v.as_str().unwrap_or("")))
            {
                out.push(json!({"op": "remove", "key": key, "value": item}));
            }
            for item in a
                .iter()
                .filter(|v| !in_b.contains(v.as_str().unwrap_or("")))
            {
                out.push(json!({"op": "add", "key": key, "value": item}));
            }
        }
        // A list or object that appears or goes away: one record per item,
        // so a removed `permissions.allow` still names each tool.
        (None, Some(Value::Object(_) | Value::Array(_)))
        | (Some(Value::Object(_) | Value::Array(_)), None) => {
            let empty = match before.or(after) {
                Some(Value::Object(_)) => json!({}),
                _ => json!([]),
            };
            walk(
                path,
                Some(before.unwrap_or(&empty)),
                Some(after.unwrap_or(&empty)),
                servers_key,
                out,
            );
        }
        (None, Some(v)) => out.push(json!({"op": "add", "key": key, "value": v})),
        (Some(v), None) => out.push(json!({"op": "remove", "key": key, "previous": v})),
        (Some(b), Some(a)) => out.push(json!({"op": "set", "key": key, "value": a, "previous": b})),
        (None, None) => {}
    }
}

/// `walk` each key of two objects: the keys of `before` in order, then the
/// keys only `after` has.
fn walk_object(
    path: &mut Vec<String>,
    before: &Map<String, Value>,
    after: &Map<String, Value>,
    servers_key: &str,
    out: &mut Vec<Value>,
) {
    let keys = before
        .keys()
        .chain(after.keys().filter(|k| !before.contains_key(*k)));
    for k in keys {
        path.push(k.clone());
        walk(path, before.get(k), after.get(k), servers_key, out);
        path.pop();
    }
}

fn is_object(v: Option<&Value>) -> bool {
    matches!(v, Some(Value::Object(_)))
}

fn all_strings(items: &[Value]) -> bool {
    items.iter().all(Value::is_string)
}

/// The log's path, for messages: `~/.keenable/changes.jsonl`, or the real
/// path under a `KEENABLE_HOME` override (as `config::config_file_shown`).
pub fn display_path() -> String {
    // KEENABLE_HOME can hold anything: keep it from driving the terminal.
    ui::one_line(&crate::config::keenable_file_shown(FILE_NAME))
}

/// Append one line for `file` when `changes` is not empty. A failure to log
/// is a warning: the config change itself already happened.
pub fn record(command: &str, client: &str, file: &Path, changes: Vec<Value>) {
    if changes.is_empty() {
        return;
    }
    let unix_time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let line = json!({
        "unix_time": unix_time,
        "command": command,
        "client": crate::commands::ide::recorded_name(client),
        "file": file.display().to_string(),
        "changes": changes,
    });
    if let Err(e) = append(&line) {
        ui::sub_warning(&format!(
            "Could not record this change in {}: {e}",
            display_path()
        ));
    }
}

fn append(line: &Value) -> std::io::Result<()> {
    let dir = crate::config::ensure_private_config_dir()?;
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(dir.join(FILE_NAME))?;
    // One write per line, so two runs at once never interleave a line.
    file.write_all(format!("{line}\n").as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_items_are_reported_one_by_one() {
        let before = json!({"permissions": {"deny": ["Bash"], "allow": ["WebFetch", "Read"]}});
        let after =
            json!({"permissions": {"deny": ["Bash", "WebSearch", "WebFetch"], "allow": ["Read"]}});
        assert_eq!(
            diff(&before, &after, "mcpServers"),
            vec![
                json!({"op": "add", "key": "permissions.deny", "value": "WebSearch"}),
                json!({"op": "add", "key": "permissions.deny", "value": "WebFetch"}),
                json!({"op": "remove", "key": "permissions.allow", "value": "WebFetch"}),
            ]
        );
    }

    #[test]
    fn a_list_that_goes_away_still_names_each_item() {
        let before = json!({"permissions": {"allow": ["WebFetch"]}});
        let after = json!({});
        assert_eq!(
            diff(&before, &after, "mcpServers"),
            vec![json!({"op": "remove", "key": "permissions.allow", "value": "WebFetch"})]
        );
        // And one that appears.
        assert_eq!(
            diff(&after, &before, "mcpServers"),
            vec![json!({"op": "add", "key": "permissions.allow", "value": "WebFetch"})]
        );
    }

    #[test]
    fn server_entries_never_carry_their_value() {
        let key = "keen_secret_key_1234";
        let before = json!({"mcpServers": {"old": {"url": "x", "headers": {"X-API-Key": key}}}});
        let after =
            json!({"mcpServers": {"keenable": {"url": "y", "headers": {"X-API-Key": key}}}});
        let changes = diff(&before, &after, "mcpServers");
        assert_eq!(
            changes,
            vec![
                json!({"op": "remove", "key": "mcpServers.old"}),
                json!({"op": "add", "key": "mcpServers.keenable"}),
            ]
        );
        assert!(!serde_json::to_string(&changes).unwrap().contains(key));
        // A changed entry is a "set", still without a value.
        let changed = json!({"mcpServers": {"old": {"url": "z"}}});
        assert_eq!(
            diff(&before, &changed, "mcpServers"),
            vec![json!({"op": "set", "key": "mcpServers.old"})]
        );
    }

    #[test]
    fn a_repaired_server_map_never_logs_its_entries() {
        let key = "keen_secret_key_1234";
        let entry = json!({"keenable": {"url": "y", "headers": {"X-API-Key": key}}});
        for before in [
            json!({"mcpServers": null}),
            json!({"mcpServers": "x"}),
            json!({}),
        ] {
            let after = json!({"mcpServers": entry});
            let changes = diff(&before, &after, "mcpServers");
            assert_eq!(
                changes,
                vec![json!({"op": "add", "key": "mcpServers.keenable"})],
                "{before}"
            );
        }
        // A server map that goes away, or turns into something else.
        let changes = diff(
            &json!({"mcpServers": entry}),
            &json!({"mcpServers": null}),
            "mcpServers",
        );
        assert_eq!(
            changes,
            vec![json!({"op": "remove", "key": "mcpServers.keenable"})]
        );
        // A whole file that wasn't an object.
        let changes = diff(&json!([1]), &json!({"mcpServers": entry}), "mcpServers");
        assert_eq!(changes, vec![json!({"op": "set", "key": ""})]);
        for c in [
            diff(&json!(null), &json!({"mcpServers": entry}), "mcpServers"),
            diff(
                &json!({"mcpServers": null}),
                &json!({"mcpServers": entry}),
                "mcpServers",
            ),
        ] {
            assert!(!serde_json::to_string(&c).unwrap().contains(key));
        }
    }

    #[test]
    fn scalars_keep_the_previous_value() {
        let before = json!({"permission": {"websearch": "allow"}});
        let after = json!({"permission": {"websearch": "deny"}});
        assert_eq!(
            diff(&before, &after, "mcp"),
            vec![
                json!({"op": "set", "key": "permission.websearch", "value": "deny", "previous": "allow"})
            ]
        );
        assert!(diff(&before, &before, "mcp").is_empty());
    }
}
