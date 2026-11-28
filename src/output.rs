//! Output mode of the agent-facing commands (`search`, `fetch`, `monitors`).
//!
//! YAML is the default. `--json` prints the same value as compact one-line
//! JSON, and `-p` / `--pretty` prints a readable view for people. Machine
//! output (YAML or JSON) and pretty result text go to stdout; headers,
//! warnings, hints and errors in pretty mode go to stderr.

use serde_json::Value;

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
    /// The mode the `-p` and `--json` flags ask for. clap rejects both at
    /// once; were both set anyway, pretty wins.
    pub fn from_flags(pretty: bool, json: bool) -> Self {
        match (pretty, json) {
            (true, _) => Self::Pretty,
            (false, true) => Self::Json,
            (false, false) => Self::Yaml,
        }
    }

    /// Pretty output for people.
    pub fn is_human(self) -> bool {
        self == Self::Pretty
    }

    /// YAML or JSON for agents and scripts.
    pub fn is_machine(self) -> bool {
        !self.is_human()
    }

    /// `data` as machine text, ending in a newline: compact JSON in JSON
    /// mode, YAML otherwise (pretty mode never prints machine output; it
    /// falls back to YAML rather than printing nothing).
    pub fn render(self, data: &Value) -> String {
        match self {
            Self::Json => format!("{}\n", serde_json::to_string(data).unwrap_or_default()),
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

/// Print `data` on stdout in the machine format of `output` (YAML or
/// JSON), through `ui::stdout` so a closed reader is not an error.
pub fn print_machine(data: &Value, output: Output) {
    ui::stdout(&output.render(data));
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
    fn flags_pick_the_mode() {
        assert_eq!(Output::from_flags(false, false), Output::Yaml);
        assert_eq!(Output::from_flags(false, true), Output::Json);
        assert_eq!(Output::from_flags(true, false), Output::Pretty);
        assert!(Output::Pretty.is_human());
        assert!(Output::Yaml.is_machine() && Output::Json.is_machine());
    }
}
