//! `keenable completion <SHELL>`: print a shell completion script.
//!
//! Everything is generated locally from the clap definition: no API call,
//! no config, no daemon.

use clap::Command;
use clap_complete::Shell;

use crate::ui;

/// The command name the scripts register completions for.
const BIN: &str = "keenable";

/// Print the completion script for `shell` to stdout.
pub fn completion(shell: Shell, cli: Command) {
    ui::stdout(&script(shell, cli));
}

/// The completion script for `shell`, generated from the `cli` command tree.
pub fn script(shell: Shell, cli: Command) -> String {
    let mut cmd = without_hidden_subcommands(cli);
    let mut out = Vec::new();
    clap_complete::generate(shell, &mut cmd, BIN, &mut out);
    String::from_utf8_lossy(&out).into_owned()
}

/// `cli` without its hidden subcommands (the internal `daemon`).
///
/// clap_complete's generators list hidden subcommands too, and clap has no
/// way to remove a subcommand, so the top level is rebuilt from its parts:
/// the parts a completion script reads (arguments, groups, subcommands,
/// about, version). Only the top level has hidden subcommands; a test checks
/// that no level below does.
fn without_hidden_subcommands(cli: Command) -> Command {
    let mut cmd = Command::new(BIN)
        .args(cli.get_arguments().cloned())
        .groups(cli.get_groups().cloned())
        .subcommands(cli.get_subcommands().filter(|s| !s.is_hide_set()).cloned())
        .subcommand_required(cli.is_subcommand_required_set())
        .arg_required_else_help(cli.is_arg_required_else_help_set());
    if let Some(about) = cli.get_about() {
        cmd = cmd.about(about.clone());
    }
    if cli.get_version().is_some() {
        cmd = cmd.version(env!("CARGO_PKG_VERSION"));
    }
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::ValueEnum;

    fn hidden_subcommands(cmd: &Command, path: &str, found: &mut Vec<String>) {
        for sub in cmd.get_subcommands() {
            let sub_path = format!("{path} {}", sub.get_name());
            if sub.is_hide_set() {
                found.push(sub_path.clone());
            }
            hidden_subcommands(sub, &sub_path, found);
        }
    }

    #[test]
    fn every_shell_gets_a_script_with_the_subcommands() {
        for shell in Shell::value_variants() {
            let out = script(*shell, crate::cli_command());
            assert!(!out.trim().is_empty(), "{shell}: empty script");
            assert!(
                out.contains("keenable"),
                "{shell}: no `keenable` in the script"
            );
            for sub in ["search", "fetch", "monitors", "completion"] {
                assert!(out.contains(sub), "{shell}: no `{sub}` subcommand");
            }
        }
    }

    #[test]
    fn scripts_leave_out_the_hidden_daemon_subcommand() {
        for shell in Shell::value_variants() {
            let out = script(*shell, crate::cli_command());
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
    fn only_the_top_level_has_hidden_subcommands() {
        let cli = crate::cli_command();
        assert!(
            cli.get_subcommands()
                .any(|s| s.get_name() == "daemon" && s.is_hide_set()),
            "the daemon subcommand is expected to be hidden"
        );
        let mut found = Vec::new();
        for sub in cli.get_subcommands() {
            hidden_subcommands(sub, sub.get_name(), &mut found);
        }
        assert!(
            found.is_empty(),
            "without_hidden_subcommands only strips the top level; hidden below it: {found:?}"
        );
    }

    #[test]
    fn the_rebuilt_tree_keeps_every_visible_subcommand_and_global_flag() {
        let cli = crate::cli_command();
        let visible: Vec<String> = cli
            .get_subcommands()
            .filter(|s| !s.is_hide_set())
            .map(|s| s.get_name().to_owned())
            .collect();
        let mut rebuilt = without_hidden_subcommands(crate::cli_command());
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
