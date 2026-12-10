//! `keenable completion <SHELL>`: print a shell completion script.
//!
//! Everything is generated locally from the clap definition: no API call,
//! no config, no daemon.

use clap::{Command, CommandFactory};
use clap_complete::Shell;

use crate::ui;

/// The command name the scripts register completions for.
const BIN: &str = "keenable";

/// Print the completion script for `shell` to stdout.
pub fn completion(shell: Shell) {
    ui::stdout(&script(shell));
}

/// The completion script for `shell`, generated from the CLI's command tree.
pub fn script(shell: Shell) -> String {
    let mut cmd = visible_only(&crate::Cli::command());
    let mut out = Vec::new();
    clap_complete::generate(shell, &mut cmd, BIN, &mut out);
    let script = String::from_utf8_lossy(&out).into_owned();
    match shell {
        Shell::PowerShell => descend_only_through_subcommands_powershell(&script),
        Shell::Elvish => descend_only_through_subcommands_elvish(&script),
        _ => script,
    }
}

// clap_complete's PowerShell and elvish scripts (4.6.9) find the command
// being completed by joining every word before the first flag, so a
// positional argument counts as a subcommand: `keenable search rust --pre`
// looks up `keenable;search;rust`, which doesn't exist (PowerShell offers
// nothing, elvish fails on the missing map key). The two functions below
// replace that loop with one that only descends into known subcommands and
// skips every other word (flags, their values, positionals). They patch the
// generator's exact text and panic if it changed (a clap_complete upgrade);
// the unit tests run them for every shell, so that fails in CI, not for users.

/// The PowerShell loop as clap_complete 4.6.9 writes it.
const POWERSHELL_LOOP: &str = r#"    $command = @(
        'keenable'
        for ($i = 1; $i -lt $commandElements.Count; $i++) {
            $element = $commandElements[$i]
            if ($element -isnot [StringConstantExpressionAst] -or
                $element.StringConstantType -ne [StringConstantType]::BareWord -or
                $element.Value.StartsWith('-') -or
                $element.Value -eq $wordToComplete) {
                break
        }
        $element.Value
    }) -join ';'
"#;

fn descend_only_through_subcommands_powershell(script: &str) -> String {
    // The switch's case labels (`        'keenable;search' {`) are every
    // command path the script knows.
    let paths: Vec<String> = script
        .lines()
        .filter_map(|l| l.strip_prefix("        '")?.strip_suffix("' {"))
        .map(|p| format!("'{p}'"))
        .collect();
    let new_loop = format!(
        r#"    $commands = @({})
    $command = 'keenable'
    for ($i = 1; $i -lt $commandElements.Count; $i++) {{
        $element = $commandElements[$i]
        # Only the words before the one at the cursor: the word being
        # completed ends at the cursor, and later words end after it.
        if ($element.Extent.EndOffset -ge $cursorPosition) {{
            break
        }}
        if ($element -isnot [StringConstantExpressionAst]) {{
            continue
        }}
        if ($element.StringConstantType -eq [StringConstantType]::BareWord -and
            $commands -contains "$command;$($element.Value)") {{
            $command = "$command;$($element.Value)"
        }}
    }}
"#,
        paths.join(", ")
    );
    patch(script, POWERSHELL_LOOP, &new_loop, "PowerShell")
}

/// The elvish loop as clap_complete 4.6.9 writes it, and the lookup after
/// the completions map.
const ELVISH_LOOP: &str = r#"    var command = 'keenable'
    for word $words[1..-1] {
        if (str:has-prefix $word '-') {
            break
        }
        set command = $command';'$word
    }
"#;
const ELVISH_LOOKUP: &str = "    ]\n    $completions[$command]\n}\n";

fn descend_only_through_subcommands_elvish(script: &str) -> String {
    // The new loop needs the completions map (its keys are the command
    // paths), so it moves after the map.
    let script = patch(script, ELVISH_LOOP, "", "elvish");
    let lookup = r#"    ]
    var command = 'keenable'
    for word $words[1..-1] {
        if (has-key $completions $command';'$word) {
            set command = $command';'$word
        }
    }
    $completions[$command]
}
"#;
    patch(&script, ELVISH_LOOKUP, lookup, "elvish")
}

/// `script` with its one `old` replaced by `new`; panics when `old` isn't
/// there exactly once (the generator's output changed).
fn patch(script: &str, old: &str, new: &str, shell: &str) -> String {
    assert_eq!(
        script.matches(old).count(),
        1,
        "the {shell} completion script changed: update completion.rs for the new clap_complete"
    );
    script.replacen(old, new, 1)
}

/// `cmd` without anything hidden, at every level: the internal `daemon`
/// subcommand and hidden flags such as the deprecated `fetch --live`.
///
/// Most of clap_complete's generators list hidden subcommands and flags too,
/// and clap has no way to remove either, so each level is rebuilt from the
/// parts a completion script reads: arguments, groups (without the hidden
/// arguments), subcommands, about, visible aliases, version.
fn visible_only(cmd: &Command) -> Command {
    let hidden: Vec<&clap::Id> = cmd
        .get_arguments()
        .filter(|a| a.is_hide_set())
        .map(|a| a.get_id())
        .collect();
    let groups = cmd.get_groups().map(|g| {
        let mut g = g.clone();
        let multiple = g.is_multiple();
        clap::ArgGroup::new(g.get_id().clone())
            .args(g.get_args().filter(|id| !hidden.contains(id)).cloned())
            .multiple(multiple)
            .required(g.is_required_set())
    });
    let mut out = Command::new(cmd.get_name().to_owned())
        .args(cmd.get_arguments().filter(|a| !a.is_hide_set()).cloned())
        .groups(groups)
        .subcommands(
            cmd.get_subcommands()
                .filter(|s| !s.is_hide_set())
                .map(visible_only),
        )
        .visible_aliases(cmd.get_visible_aliases().map(str::to_owned))
        .subcommand_required(cmd.is_subcommand_required_set())
        .arg_required_else_help(cmd.is_arg_required_else_help_set());
    if let Some(version) = cmd.get_version() {
        out = out.version(version.to_owned());
    }
    if let Some(about) = cmd.get_about() {
        out = out.about(about.clone());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::ValueEnum;

    /// Every hidden subcommand or argument in `cmd`'s tree, as paths.
    fn hidden_items(cmd: &Command, path: &str, found: &mut Vec<String>) {
        for arg in cmd.get_arguments().filter(|a| a.is_hide_set()) {
            found.push(format!("{path} --{}", arg.get_id()));
        }
        for sub in cmd.get_subcommands() {
            let sub_path = format!("{path} {}", sub.get_name());
            if sub.is_hide_set() {
                found.push(sub_path.clone());
            }
            hidden_items(sub, &sub_path, found);
        }
    }

    #[test]
    fn every_shell_gets_a_script_with_the_subcommands_but_not_the_daemon() {
        for shell in Shell::value_variants() {
            let out = script(*shell);
            assert!(!out.trim().is_empty(), "{shell}: empty script");
            assert!(
                out.contains("keenable"),
                "{shell}: no `keenable` in the script"
            );
            for sub in ["search", "fetch", "monitors", "completion"] {
                assert!(out.contains(sub), "{shell}: no `{sub}` subcommand");
            }
            // The daemon's about text (zsh, fish, powershell, elvish) and its
            // bash case label; "daemon" alone also appears in --verbose's help.
            assert!(
                !out.contains("Run the background daemon"),
                "{shell}: lists the hidden daemon subcommand"
            );
            assert!(!out.contains("keenable__daemon"), "{shell}: daemon case");
            assert!(!out.contains(",daemon)"), "{shell}: daemon case");
        }
    }

    #[test]
    fn powershell_and_elvish_descend_only_through_known_subcommands() {
        let ps = script(Shell::PowerShell);
        assert!(
            !ps.contains("$element.Value.StartsWith('-')"),
            "old loop left"
        );
        let paths = ps
            .lines()
            .find_map(|l| l.trim().strip_prefix("$commands = @("))
            .expect("the PowerShell script lists its command paths");
        for path in [
            "'keenable'",
            "'keenable;search'",
            "'keenable;monitors;create'",
        ] {
            assert!(paths.contains(path), "{path} missing from {paths}");
        }
        assert!(!paths.contains("daemon"));

        let elv = script(Shell::Elvish);
        assert!(!elv.contains("str:has-prefix $word '-'"), "old loop left");
        let lookup = elv.find("has-key $completions").expect("new loop");
        let map = elv.find("var completions = [").unwrap();
        assert!(map < lookup, "the loop must run after the map is defined");
    }

    #[test]
    fn nothing_hidden_survives_at_any_level() {
        let cli = crate::Cli::command();
        let mut before = Vec::new();
        hidden_items(&cli, "keenable", &mut before);
        for expected in ["keenable daemon", "keenable fetch --live"] {
            assert!(
                before.iter().any(|p| p == expected),
                "{expected} not hidden: {before:?}"
            );
        }
        let mut after = Vec::new();
        let mut rebuilt = visible_only(&cli);
        rebuilt.build();
        hidden_items(&rebuilt, "keenable", &mut after);
        assert!(after.is_empty(), "hidden items left: {after:?}");
    }

    #[test]
    fn no_script_offers_the_hidden_live_flag_of_fetch() {
        // `monitors create` / `update` have a visible --live of their own, so
        // the scripts are generated from `fetch` alone.
        let cli = crate::Cli::command();
        let fetch = cli
            .find_subcommand("fetch")
            .expect("fetch subcommand")
            .clone();
        let mut tree = visible_only(&Command::new(BIN).subcommand(fetch));
        for shell in Shell::value_variants() {
            let mut raw = Vec::new();
            clap_complete::generate(*shell, &mut tree, BIN, &mut raw);
            let out = String::from_utf8_lossy(&raw);
            // fish spells long flags `-l live`, the others `--live`.
            assert!(
                !out.contains("--live") && !out.contains("-l live"),
                "{shell}: offers the hidden --live"
            );
            assert!(
                out.contains("max-age-hours"),
                "{shell}: misses --max-age-hours"
            );
        }
    }

    #[test]
    fn the_rebuilt_tree_keeps_every_visible_subcommand_and_global_flag() {
        let cli = crate::Cli::command();
        let visible: Vec<String> = cli
            .get_subcommands()
            .filter(|s| !s.is_hide_set())
            .map(|s| s.get_name().to_owned())
            .collect();
        let mut rebuilt = visible_only(&crate::Cli::command());
        let names: Vec<String> = rebuilt
            .get_subcommands()
            .map(|s| s.get_name().to_owned())
            .collect();
        assert_eq!(names, visible);
        rebuilt.build();
        let search = rebuilt.find_subcommand("search").unwrap();
        assert!(
            search
                .get_arguments()
                .any(|a| a.get_long() == Some("verbose")),
            "the global --verbose flag reaches subcommands"
        );
        assert!(
            rebuilt
                .get_arguments()
                .any(|a| a.get_long() == Some("version"))
        );
    }
}
