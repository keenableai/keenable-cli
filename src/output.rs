//! Output mode of the agent-facing commands (`search`, `fetch`, `monitors`).
//!
//! YAML is the default. `--json` prints the same value as compact one-line
//! JSON, and `-p` / `--pretty` prints a readable view for people. Machine
//! output (YAML or JSON) and pretty result text go to stdout; headers,
//! warnings, hints and errors in pretty mode go to stderr.

use serde_json::Value;

use crate::filter::{self, Shape};
use crate::ui;

/// How a command prints its result and its errors.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Output {
    /// YAML on stdout (the default, for agents).
    #[default]
    Yaml,
    /// Compact one-line JSON on stdout (`--json`, for scripts and agents).
    Json,
    /// A readable view (`-p` / `--pretty`, for people).
    Pretty,
}

impl Output {
    /// Pretty output for people.
    pub fn is_human(self) -> bool {
        self == Self::Pretty
    }

    /// YAML or JSON for agents and scripts.
    pub fn is_machine(self) -> bool {
        !self.is_human()
    }

    /// `data` as machine text, ending in a newline: compact JSON in JSON
    /// mode, YAML otherwise.
    pub fn render(self, data: &Value) -> String {
        match self {
            Self::Json => {
                let mut text = one_line_json(&serde_json::to_string(data).unwrap_or_default());
                text.push('\n');
                text
            }
            Self::Yaml | Self::Pretty => match serde_yaml::to_string(data) {
                Ok(yaml) => yaml,
                Err(_) => format!(
                    "{}\n",
                    serde_json::to_string_pretty(data).unwrap_or_default()
                ),
            },
        }
    }
}

/// `json` with U+0085, U+2028 and U+2029 escaped. serde_json writes them
/// raw inside strings (from page text), and readers that split on Unicode
/// line breaks (Python's `splitlines`) would see several lines. They can
/// only occur inside JSON strings, so the escapes are exact.
pub(crate) fn one_line_json(json: &str) -> String {
    if !json.contains(['\u{85}', '\u{2028}', '\u{2029}']) {
        return json.to_string();
    }
    json.replace('\u{85}', "\\u0085")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

/// Print `data` on stdout in the machine format of `output` (YAML or
/// JSON), through `ui::stdout` so a closed reader is not an error.
pub fn print_machine(data: &Value, output: Output) {
    ui::stdout(&output.render(data));
}

/// Print a successful answer in the machine format of `output`, with
/// `--fields` / `--jq` applied when given (both imply JSON). `shape` says
/// where the answer's result items are. Errors never come here: they go
/// through `print_machine` unfiltered.
pub fn print_result(data: &Value, output: Output, shape: Shape) {
    match filter::installed() {
        Some(selection) if output == Output::Json => filter::print(data, shape, selection),
        _ => print_machine(data, output),
    }
}

/// `print_result` for one line of line-at-a-time output (`--jsonl`,
/// `search --batch`): the same filtering, without the missing-field
/// warnings, which the caller prints once for the whole run.
pub fn print_result_line(data: &Value, output: Output, shape: Shape) {
    match filter::installed() {
        Some(selection) if output == Output::Json => filter::print_selected(data, shape, selection),
        _ => print_machine(data, output),
    }
}

/// The missing-field warnings of `--fields` over `data` (see
/// `filter::warn_missing`), for line-at-a-time output.
pub fn warn_missing_fields(data: &Value, output: Output, shape: Shape) {
    if let Some(selection) = filter::installed().filter(|_| output == Output::Json) {
        filter::warn_missing(data, shape, selection);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> Value {
        json!({
            "query": "rust async",
            "mode": "pro",
            "results": [
                {"url": "https://example.com/a", "title": "A: \"quoted\"\nnext line", "score": 0.5},
                {"url": "https://example.com/b", "title": "B", "published_at": null}
            ],
            "usage": {"credits_remaining": 41.25},
            "warnings": [],
            "truncated": false
        })
    }

    #[test]
    fn json_and_yaml_of_the_same_value_parse_back_equal() {
        let data = sample();
        let from_json: Value = serde_json::from_str(&Output::Json.render(&data)).unwrap();
        let from_yaml: Value = serde_yaml::from_str(&Output::Yaml.render(&data)).unwrap();
        assert_eq!(from_json, data);
        assert_eq!(from_yaml, data);
        assert_eq!(from_json, from_yaml);
    }

    #[test]
    fn json_is_one_line_and_keeps_the_key_order() {
        let text = Output::Json.render(&sample());
        assert!(text.ends_with('\n'));
        assert_eq!(text.trim_end().lines().count(), 1, "{text}");
        let keys: Vec<String> = serde_json::from_str::<serde_json::Map<String, Value>>(&text)
            .unwrap()
            .keys()
            .cloned()
            .collect();
        assert_eq!(
            keys,
            ["query", "mode", "results", "usage", "warnings", "truncated"]
        );
    }

    #[test]
    fn json_escapes_unicode_line_breaks() {
        let data = json!({"content": "a\u{2028}b\u{2029}c\u{85}d\ne"});
        let text = Output::Json.render(&data);
        assert_eq!(text, "{\"content\":\"a\\u2028b\\u2029c\\u0085d\\ne\"}\n");
        assert_eq!(text.lines().count(), 1);
        assert!(!text.contains(['\u{85}', '\u{2028}', '\u{2029}']));
        let back: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(back, data);
    }

    #[test]
    fn only_pretty_is_human() {
        assert!(Output::Pretty.is_human());
        assert!(Output::Yaml.is_machine() && Output::Json.is_machine());
    }
}
