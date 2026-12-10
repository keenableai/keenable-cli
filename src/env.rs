//! Environment switches for headless use (CI, agents): `KEENABLE_YES` acts
//! as `--yes` for `configure-mcp` and `reset` (never for `monitors delete`,
//! which deletes for good: only its explicit `--yes` skips the prompt), and
//! `KEENABLE_NON_INTERACTIVE` makes a plain `keenable login` behave as
//! `keenable login --non-interactive`. Neither changes anything when unset.

use crate::ui;

const YES_ENV: &str = "KEENABLE_YES";
const NON_INTERACTIVE_ENV: &str = "KEENABLE_NON_INTERACTIVE";

/// Parse a switch value: `1`, `true`, `yes`, `on` turn it on (any case,
/// surrounding spaces ignored); empty, `0`, `false`, `no`, `off` leave it
/// off; anything else is unrecognized (`None`).
fn parse_switch(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "" | "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// Whether the switch `name` is on. An unrecognized value counts as off
/// and prints a one-line warning on stderr, so a typo doesn't go unseen.
fn switch_on(name: &str) -> bool {
    let Some(raw) = std::env::var_os(name) else {
        return false;
    };
    let value = raw.to_string_lossy();
    parse_switch(&value).unwrap_or_else(|| {
        ui::warning_line(&unrecognized_message(name, &value));
        false
    })
}

fn unrecognized_message(name: &str, value: &str) -> String {
    format!("ignoring {name}={value:?}: set it to 1, true, yes or on to turn it on")
}

/// `--yes`, or else `KEENABLE_YES`: skip confirmation prompts. The variable
/// is read (and may warn) only when the flag is not given.
pub fn yes_or(flag: bool) -> bool {
    flag || switch_on(YES_ENV)
}

/// `KEENABLE_NON_INTERACTIVE` is on: a plain `keenable login` runs as
/// `keenable login --non-interactive`.
pub fn non_interactive() -> bool {
    switch_on(NON_INTERACTIVE_ENV)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truthy_values_turn_a_switch_on_in_any_case() {
        for v in [
            "1", "true", "TRUE", "True", "yes", "YES", "on", "On", " 1 ", "yes\n",
        ] {
            assert_eq!(parse_switch(v), Some(true), "{v:?}");
        }
    }

    #[test]
    fn empty_and_falsy_values_leave_a_switch_off() {
        for v in ["", "  ", "0", "false", "FALSE", "no", "No", "off", "OFF"] {
            assert_eq!(parse_switch(v), Some(false), "{v:?}");
        }
    }

    #[test]
    fn other_values_are_unrecognized() {
        for v in [
            "2",
            "y",
            "n",
            "t",
            "enabled",
            "yes please",
            "-1",
            "truee",
            "1.0",
        ] {
            assert_eq!(parse_switch(v), None, "{v:?}");
        }
    }

    #[test]
    fn the_warning_names_the_variable_and_the_accepted_values() {
        let msg = unrecognized_message(YES_ENV, "maybe");
        assert_eq!(
            msg,
            "ignoring KEENABLE_YES=\"maybe\": set it to 1, true, yes or on to turn it on"
        );
        // A value with a newline stays on one line ({:?} escapes it).
        assert!(!unrecognized_message(YES_ENV, "a\nb").contains('\n'));
    }
}
