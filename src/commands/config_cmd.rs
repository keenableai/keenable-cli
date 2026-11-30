use colored::Colorize;

use crate::config;
use crate::constants::SEARCH_MODES;
use crate::ui;

/// The allowed values of a boolean key, stored as a JSON boolean.
const BOOL_VALUES: &[&str] = &["true", "false"];

/// Known config keys and their allowed values.
const KNOWN_KEYS: &[(&str, &[&str])] = &[
    ("default_search_mode", SEARCH_MODES),
    ("forced_search_mode", SEARCH_MODES),
    // Set by "Proceed and don't ask again" at the configure-mcp prompt.
    ("skip_setup_confirmation", BOOL_VALUES),
];

/// A stored value as `config` shows it: a string, or a boolean for the
/// boolean keys. Anything else (a hand-edited number, say) counts as unset.
fn shown_value(allowed: &[&str], value: &serde_json::Value) -> Option<String> {
    if allowed == BOOL_VALUES {
        return value.as_bool().map(|b| b.to_string());
    }
    value.as_str().map(str::to_string)
}

/// The JSON value `config set` stores for `value`.
fn stored_value(allowed: &[&str], value: &str) -> serde_json::Value {
    if allowed == BOOL_VALUES {
        serde_json::Value::Bool(value == "true")
    } else {
        serde_json::Value::String(value.to_string())
    }
}

fn find_key(key: &str) -> Option<&'static (&'static str, &'static [&'static str])> {
    KNOWN_KEYS.iter().find(|(k, _)| *k == key)
}

/// An unknown key is a usage error, like clap's: exit 2.
fn exit_unknown_key(key: &str) -> ! {
    let known: Vec<&str> = KNOWN_KEYS.iter().map(|(k, _)| *k).collect();
    ui::error(&format!(
        "Unknown config key \"{}\". Known keys: {}",
        key,
        known.join(", ")
    ));
    eprintln!();
    std::process::exit(2);
}

pub fn config_view() {
    ui::header("keenable config");

    let cfg = config::get_config();
    let mut found = false;
    for (key, allowed) in KNOWN_KEYS {
        if let Some(val) = shown_value(allowed, &cfg[key]) {
            eprintln!("   {} = {}", key.bold(), val.green());
            found = true;
        } else {
            eprintln!(
                "   {} {}",
                key.dimmed(),
                format!("(not set, allowed: {})", allowed.join(", ")).dimmed()
            );
        }
    }
    if !found {
        eprintln!();
        ui::hint("Set a value with: keenable config set <key> <value>");
    }
    eprintln!();
}

pub fn config_get(key: &str) {
    let Some((_, allowed)) = find_key(key) else {
        exit_unknown_key(key);
    };

    let cfg = config::get_config();
    match shown_value(allowed, &cfg[key]) {
        Some(val) => crate::ui::stdout(&format!("{}\n", val)),
        // Distinguishable from an empty value for scripts.
        None => std::process::exit(1),
    }
}

pub fn config_set(key: &str, value: &str) {
    let Some(entry) = find_key(key) else {
        exit_unknown_key(key);
    };

    let (_, allowed) = entry;
    if !allowed.contains(&value) {
        ui::error(&format!(
            "Invalid value \"{}\" for {}. Allowed: {}",
            value,
            key,
            allowed.join(", ")
        ));
        eprintln!();
        // A usage error, like clap's: exit 2.
        std::process::exit(2);
    }

    config::set_config_value(key, stored_value(allowed, value));
    ui::success(&format!("{} = {}", key, value));
    eprintln!();
}

pub fn config_unset(key: &str) {
    if find_key(key).is_none() {
        exit_unknown_key(key);
    }

    config::remove_config_value(key);
    ui::success(&format!("{} unset", key));
    eprintln!();
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn boolean_keys_are_stored_and_shown_as_booleans() {
        let (_, allowed) = find_key("skip_setup_confirmation").unwrap();
        assert_eq!(stored_value(allowed, "true"), json!(true));
        assert_eq!(stored_value(allowed, "false"), json!(false));
        assert_eq!(shown_value(allowed, &json!(true)).as_deref(), Some("true"));
        assert_eq!(
            shown_value(allowed, &json!(false)).as_deref(),
            Some("false")
        );
        // The CLI reads it with as_bool: a string is not a set value.
        assert_eq!(shown_value(allowed, &json!("true")), None);
    }

    #[test]
    fn string_keys_stay_strings() {
        let (_, allowed) = find_key("default_search_mode").unwrap();
        assert_eq!(stored_value(allowed, "deep"), json!("deep"));
        assert_eq!(
            shown_value(allowed, &json!("deep")).as_deref(),
            Some("deep")
        );
        assert_eq!(shown_value(allowed, &json!(true)), None);
    }
}
