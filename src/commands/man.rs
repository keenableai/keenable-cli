//! `keenable man [--dir DIR]`: man pages generated from the clap definition.
//!
//! Hidden: it exists to (re)generate the pages committed under `man/man1/`,
//! which every release archive ships. Everything is local: no API call, no
//! config, no daemon.
//!
//! The pages carry no version and no date, so they change only when the
//! clap definition (help text, flags, subcommands) does, and a release's
//! version bump never makes the committed pages stale.

use std::fmt::Write;
use std::path::Path;

use clap::{ArgAction, Command, CommandFactory};
use clap_mangen::Man;

use crate::ui;

/// The man section: user commands.
const SECTION: &str = "1";

/// The `.TH` source field (normally "name version"; the version is left out).
const SOURCE: &str = "keenable";

/// The `.TH` manual field.
const MANUAL: &str = "Keenable CLI";

/// `keenable man`: print the top-level page, or with `dir` write every page.
pub fn man(dir: Option<&Path>) {
    let Some(dir) = dir else {
        let cmd = prepared();
        ui::stdout(&render(&cmd, cmd.get_name()));
        return;
    };
    let pages = pages();
    if let Err(e) = write_pages(dir, &pages) {
        ui::error(&format!(
            "Could not write man pages to {}: {e}",
            dir.display()
        ));
        ui::hint("Pass a directory you can write to with --dir");
        std::process::exit(1);
    }
    ui::success(&format!(
        "Wrote {} man pages to {}",
        pages.len(),
        dir.display()
    ));
}

fn write_pages(dir: &Path, pages: &[(String, String)]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    for (name, roff) in pages {
        std::fs::write(dir.join(name), roff)?;
    }
    Ok(())
}

/// Every page as (file name, roff): `keenable.1` first, then one page per
/// visible subcommand, depth first in definition order
/// (`keenable-monitors.1`, `keenable-monitors-create.1`, ...). Hidden
/// subcommands (`daemon`, `man`) and clap's `help` subcommands get no page.
pub fn pages() -> Vec<(String, String)> {
    let mut out = Vec::new();
    collect(&prepared(), &mut out);
    out
}

/// The CLI's command tree, built (so nested commands get their display
/// names, `keenable-monitors-create`) and without `help` subcommands.
fn prepared() -> Command {
    let mut cmd = without_help_subcommands(crate::Cli::command());
    cmd.build();
    cmd
}

fn collect(cmd: &Command, out: &mut Vec<(String, String)>) {
    let name = cmd.get_display_name().unwrap_or_else(|| cmd.get_name());
    out.push((format!("{name}.{SECTION}"), render(cmd, name)));
    for sub in cmd.get_subcommands().filter(|s| !s.is_hide_set()) {
        collect(sub, out);
    }
}

/// `cmd` and every command below it without clap's generated `help`
/// subcommand, which would otherwise get a page of its own
/// (`keenable-monitors-help.1`) and a line in its parent's list.
fn without_help_subcommands(cmd: Command) -> Command {
    let names: Vec<String> = cmd
        .get_subcommands()
        .map(|s| s.get_name().to_owned())
        .collect();
    let mut cmd = cmd.disable_help_subcommand(true);
    for name in names {
        cmd = cmd.mut_subcommand(name, without_help_subcommands);
    }
    cmd
}

/// One page titled `title`: clap_mangen's render, adjusted by [`adjust`].
fn render(cmd: &Command, title: &str) -> String {
    let mut out = Vec::new();
    Man::new(cmd.clone())
        .section(SECTION)
        .render(&mut out)
        .expect("rendering into a Vec does not fail");
    adjust(&String::from_utf8_lossy(&out), title, &synopsis(cmd))
}

/// The SYNOPSIS line, as roff. clap_mangen 0.3.1 leaves out option values
/// and repetition (`[--max-chars]`, `<URL>`), which reads as if `--max-chars`
/// took no value; this writes `[--max-chars <MAX_CHARS>]` and `<URL>...`.
fn synopsis(cmd: &Command) -> String {
    let name = cmd.get_bin_name().unwrap_or_else(|| cmd.get_name());
    let mut line = bold(name);
    let mut args: Vec<_> = cmd.get_arguments().filter(|a| !a.is_hide_set()).collect();
    // Optional options, then required ones, then the positionals in order.
    args.sort_by_key(|a| (a.is_positional(), !a.is_positional() && a.is_required_set()));
    for arg in args {
        let mut text = match (arg.get_short(), arg.get_long()) {
            (Some(s), Some(l)) => format!("{}|{}", bold(&format!("-{s}")), bold(&format!("--{l}"))),
            (Some(s), None) => bold(&format!("-{s}")),
            (None, Some(l)) => bold(&format!("--{l}")),
            (None, None) => String::new(),
        };
        let values = arg.get_num_args().expect("the command is built");
        if values.takes_values() {
            let names = arg
                .get_value_names()
                .map(|n| n.join(" "))
                .unwrap_or_else(|| arg.get_id().as_str().to_uppercase());
            let value = format!("<{}>", italic(&names));
            if !text.is_empty() {
                text.push(' ');
            }
            if values.min_values() == 0 {
                write!(text, "[{value}]").unwrap();
            } else {
                text.push_str(&value);
            }
        }
        // Several words for one occurrence (`<URL>...`) vs the option given
        // again, one value each time (`[--exclude-domain <DOMAIN>]...`).
        if values.max_values() > 1 {
            text.push_str("...");
        }
        // clap gives a multi-value positional the Append action too: its
        // ellipsis is the one above.
        let repeated = if !arg.is_positional()
            && matches!(arg.get_action(), ArgAction::Append | ArgAction::Count)
        {
            "..."
        } else {
            ""
        };
        if arg.is_required_set() {
            write!(line, " {text}{repeated}").unwrap();
        } else {
            write!(line, " [{text}]{repeated}").unwrap();
        }
    }
    if cmd.has_subcommands() {
        let sub = italic("command");
        if cmd.is_subcommand_required_set() {
            write!(line, " <{sub}>").unwrap();
        } else {
            write!(line, " [{sub}]").unwrap();
        }
    }
    line
}

/// `text` in bold, escaped for a roff line.
fn bold(text: &str) -> String {
    format!("\\fB{}\\fR", roff_escape(text))
}

/// `text` in italics, escaped for a roff line.
fn italic(text: &str) -> String {
    format!("\\fI{}\\fR", roff_escape(text))
}

/// Escapes text for a roff line: backslashes and hyphens (so `-` is never a
/// hyphenation point and copies as ASCII).
fn roff_escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('-', "\\-")
}

/// Four changes to clap_mangen's roff:
/// - our own `.TH` line: clap_mangen writes an empty date as nothing at all,
///   which shifts the source and manual into the date and source fields, and
///   its default source is "name version";
/// - our own SYNOPSIS line ([`synopsis`]), with option values and repetition;
/// - no VERSION section, so a version bump leaves the pages unchanged;
/// - the EXTRA section (the `after_help` text) in no-fill mode (`.nf`): that
///   text is laid out for the terminal, with aligned columns, as in `--help`.
fn adjust(roff: &str, title: &str, synopsis: &str) -> String {
    let mut out = String::with_capacity(roff.len());
    let mut section = "";
    let mut after_heading = false;
    for line in roff.lines() {
        let heading = line.strip_prefix(".SH ");
        if let Some(name) = heading {
            if section == "EXTRA" {
                out.push_str(".fi\n");
            }
            section = name;
        }
        let first_line_of_section = std::mem::replace(&mut after_heading, heading.is_some());
        if section == "VERSION" {
            continue;
        }
        if line.starts_with(".TH ") {
            writeln!(out, ".TH {title} {SECTION} \"\" {SOURCE} \"{MANUAL}\"").unwrap();
        } else if section == "SYNOPSIS" && first_line_of_section {
            writeln!(out, "{synopsis}").unwrap();
        } else {
            out.push_str(line);
            out.push('\n');
        }
        if heading.is_some() && section == "EXTRA" {
            out.push_str(".nf\n");
        }
    }
    if section == "EXTRA" {
        out.push_str(".fi\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The directory, relative to the repository root, that holds the
    /// committed pages (a `man1` directory, so `MANPATH=<archive>/man` finds
    /// them).
    const COMMITTED_DIR: &str = "man/man1";

    /// The committed pages under man/man1 match what the current clap
    /// definition generates, so `man keenable` never drifts from `--help`.
    #[test]
    fn committed_man_pages_are_up_to_date() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(COMMITTED_DIR);
        let fix = format!("run: cargo run -- man --dir {COMMITTED_DIR}");
        let generated = pages();
        let mut problems = Vec::new();
        for (name, roff) in &generated {
            match std::fs::read_to_string(dir.join(name)) {
                Ok(committed) if committed == *roff => {}
                Ok(_) => problems.push(format!("{COMMITTED_DIR}/{name} is out of date")),
                Err(_) => problems.push(format!("{COMMITTED_DIR}/{name} is missing")),
            }
        }
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if !generated.iter().any(|(n, _)| *n == name) {
                    problems.push(format!(
                        "{COMMITTED_DIR}/{name} is not generated any more: delete it"
                    ));
                }
            }
        }
        assert!(
            problems.is_empty(),
            "the committed man pages differ from the clap definition:\n  {}\n{fix}",
            problems.join("\n  ")
        );
    }

    /// Release archives get the pages only through dist's `include`: without
    /// it every archive would ship without them and no other test would fail.
    #[test]
    fn dist_ships_the_man_directory_in_every_archive() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("dist-workspace.toml");
        let config: toml::Table = toml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let include = config["dist"]["include"].as_array().expect("dist.include");
        assert!(
            include.iter().any(|v| v.as_str() == Some("man/")),
            "dist-workspace.toml: dist.include must list \"man/\" (got {include:?})"
        );
    }

    #[test]
    fn the_top_level_page_has_name_synopsis_and_every_visible_subcommand() {
        let pages = pages();
        let (name, roff) = &pages[0];
        assert_eq!(name, "keenable.1");
        assert!(roff.contains(".TH keenable 1"), "no .TH line:\n{roff}");
        for section in ["NAME", "SYNOPSIS", "DESCRIPTION", "OPTIONS", "SUBCOMMANDS"] {
            assert!(roff.contains(&format!(".SH {section}\n")), "no {section}");
        }
        let cli = crate::Cli::command();
        for sub in cli.get_subcommands().filter(|s| !s.is_hide_set()) {
            // clap_mangen escapes "-" as "\-" in roff text.
            let entry = format!("keenable\\-{}(1)", sub.get_name().replace('-', "\\-"));
            assert!(roff.contains(&entry), "no {entry} in keenable.1");
        }
        assert!(!roff.contains("daemon(1)"), "lists the hidden daemon");
        assert!(!roff.contains("keenable\\-man(1)"), "lists the hidden man");
        assert!(!roff.contains("keenable\\-help(1)"), "lists clap's help");
    }

    #[test]
    fn one_page_per_visible_subcommand_and_none_for_hidden_ones() {
        let names: Vec<String> = pages().into_iter().map(|(n, _)| n).collect();
        assert_eq!(names[0], "keenable.1");
        for name in [
            "keenable-search.1",
            "keenable-fetch.1",
            "keenable-monitors.1",
            "keenable-monitors-create.1",
            "keenable-config-set.1",
            "keenable-status.1",
            "keenable-docs.1",
            "keenable-doctor.1",
            "keenable-completion.1",
        ] {
            assert!(names.iter().any(|n| n == name), "no {name}");
        }
        for name in ["keenable-daemon.1", "keenable-man.1"] {
            assert!(!names.iter().any(|n| n == name), "{name} is hidden");
        }
        assert!(!names.iter().any(|n| n.ends_with("-help.1")), "{names:?}");
    }

    #[test]
    fn pages_carry_no_version_or_date() {
        let version = env!("CARGO_PKG_VERSION");
        for (name, roff) in pages() {
            assert!(!roff.contains(".SH VERSION"), "{name}: VERSION section");
            assert!(!roff.contains(version), "{name}: contains {version}");
            let th = roff.lines().find(|l| l.starts_with(".TH ")).unwrap();
            assert!(
                th.ends_with(" 1 \"\" keenable \"Keenable CLI\""),
                "{name}: unexpected .TH line {th:?}"
            );
            assert!(roff.contains(".SH SYNOPSIS\n"), "{name}: no SYNOPSIS");
        }
    }

    /// Options show the value they take and repeatable arguments say so:
    /// `keenable fetch --max-chars https://...` must not read as valid.
    #[test]
    fn the_synopsis_shows_option_values_and_repetition() {
        let pages = pages();
        let synopsis_of = |page: &str| {
            let (_, roff) = pages.iter().find(|(n, _)| n == page).unwrap();
            let mut lines = roff.lines().skip_while(|l| *l != ".SH SYNOPSIS");
            lines.nth(1).unwrap().to_owned()
        };
        let fetch = synopsis_of("keenable-fetch.1");
        for part in [
            "[\\fB\\-\\-max\\-chars\\fR <\\fIMAX_CHARS\\fR>]",
            "[\\fB\\-p\\fR|\\fB\\-\\-pretty\\fR]",
            // One --fields value per occurrence, repeatable: ... outside.
            "[\\fB\\-\\-fields\\fR <\\fIFIELDS\\fR>]...",
            // Several URLs after one `fetch`: ... on the operand.
            " <\\fIURL\\fR>...",
        ] {
            assert!(fetch.contains(part), "no {part} in {fetch}");
        }
        assert!(!fetch.contains("FIELDS\\fR>..."), "{fetch}");
        assert!(fetch.ends_with(" <\\fIURL\\fR>..."), "{fetch}");
        for (name, roff) in &pages {
            assert!(!roff.contains("...."), "{name}: a doubled ellipsis");
        }
        // Hidden flags (the deprecated --no-schedule) stay out, as in --help.
        let (_, update_page) = pages
            .iter()
            .find(|(n, _)| n == "keenable-monitors-update.1")
            .unwrap();
        assert!(
            !update_page.contains("no\\-schedule"),
            "--no-schedule in keenable-monitors-update.1"
        );
        assert!(fetch.starts_with("\\fBkeenable fetch\\fR "), "{fetch}");
        let top = synopsis_of("keenable.1");
        assert!(top.ends_with(" <\\fIcommand\\fR>"), "{top}");
    }

    #[test]
    fn adjust_fixes_the_title_drops_version_and_keeps_extra_verbatim() {
        let roff = ".TH x 1  x 1.0\n.SH NAME\nx\n.SH SYNOPSIS\nold\n.SH EXTRA\n  a  b\nc\n.SH VERSION\nv1.0\n.SH AUTHORS\nme\n";
        assert_eq!(
            adjust(roff, "x", "new"),
            ".TH x 1 \"\" keenable \"Keenable CLI\"\n.SH NAME\nx\n.SH SYNOPSIS\nnew\n.SH EXTRA\n.nf\n  a  b\nc\n.fi\n.SH AUTHORS\nme\n"
        );
        let last = ".TH x 1\n.SH EXTRA\nc\n.SH VERSION\nv1\n";
        assert_eq!(
            adjust(last, "x", "new"),
            ".TH x 1 \"\" keenable \"Keenable CLI\"\n.SH EXTRA\n.nf\nc\n.fi\n"
        );
    }
}
