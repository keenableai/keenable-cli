//! `keenable man [--dir DIR]`: man pages generated from the clap definition.
//!
//! Hidden: it exists to (re)generate the pages committed under `man/man1/`,
//! which every release archive ships. Everything is local: no API call, no
//! config, no daemon.
//!
//! The pages carry no version and no date, so they change only when the
//! clap definition (help text, flags, subcommands) does, and a release's
//! version bump never makes the committed pages stale.

use std::path::Path;

use clap::Command;
use clap_mangen::Man;

use crate::ui;

/// The man section: user commands.
const SECTION: &str = "1";

/// The `.TH` source field (normally "name version"; the version is left out).
const SOURCE: &str = "keenable";

/// The `.TH` manual field.
const MANUAL: &str = "Keenable CLI";

/// The directory, relative to the repository root, that holds the committed
/// pages (a `man1` directory, so `MANPATH=<archive>/man` finds them).
#[cfg(test)]
const COMMITTED_DIR: &str = "man/man1";

/// `keenable man`: print the top-level page, or with `dir` write every page.
pub fn man(dir: Option<&Path>, cli: Command) {
    let pages = pages(cli);
    let Some(dir) = dir else {
        // The first page is always the top-level keenable.1.
        ui::stdout(&pages[0].1);
        return;
    };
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
pub fn pages(cli: Command) -> Vec<(String, String)> {
    let mut cmd = without_help_subcommands(cli);
    cmd.build();
    let mut out = Vec::new();
    collect(&cmd, &mut out);
    out
}

fn collect(cmd: &Command, out: &mut Vec<(String, String)>) {
    let name = cmd.get_display_name().unwrap_or_else(|| cmd.get_name());
    out.push((format!("{name}.{SECTION}"), render(cmd)));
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

/// One page: clap_mangen's render, adjusted by [`adjust`].
fn render(cmd: &Command) -> String {
    let title = cmd.get_display_name().unwrap_or_else(|| cmd.get_name());
    let mut out = Vec::new();
    Man::new(cmd.clone())
        .section(SECTION)
        .render(&mut out)
        .expect("rendering into a Vec does not fail");
    adjust(&String::from_utf8_lossy(&out), title)
}

/// Three changes to clap_mangen's roff:
/// - our own `.TH` line: clap_mangen writes an empty date as nothing at all,
///   which shifts the source and manual into the date and source fields, and
///   its default source is "name version";
/// - no VERSION section, so a version bump leaves the pages unchanged;
/// - the EXTRA section (the `after_help` text) in no-fill mode (`.nf`): that
///   text is laid out for the terminal, with aligned columns, as in `--help`.
fn adjust(roff: &str, title: &str) -> String {
    let mut out = String::with_capacity(roff.len());
    let mut section = "";
    for line in roff.lines() {
        if let Some(name) = line.strip_prefix(".SH ") {
            if section == "EXTRA" {
                out.push_str(".fi\n");
            }
            section = name;
            if section == "VERSION" {
                continue;
            }
            out.push_str(line);
            out.push('\n');
            if section == "EXTRA" {
                out.push_str(".nf\n");
            }
            continue;
        }
        if section == "VERSION" {
            continue;
        }
        if line.starts_with(".TH ") {
            out.push_str(&format!(
                ".TH {title} {SECTION} \"\" {SOURCE} \"{MANUAL}\"\n"
            ));
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    if section == "EXTRA" {
        out.push_str(".fi\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    fn visible_paths(cmd: &Command, prefix: &str, out: &mut Vec<String>) {
        for sub in cmd.get_subcommands().filter(|s| !s.is_hide_set()) {
            if sub.get_name() == "help" {
                continue;
            }
            let path = format!("{prefix}-{}", sub.get_name());
            out.push(path.clone());
            visible_paths(sub, &path, out);
        }
    }

    /// The committed pages under man/man1 match what the current clap
    /// definition generates, so `man keenable` never drifts from `--help`.
    #[test]
    fn committed_man_pages_are_up_to_date() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(COMMITTED_DIR);
        let fix = format!("run: cargo run -- man --dir {COMMITTED_DIR}");
        let generated = pages(crate::Cli::command());
        let mut problems = Vec::new();
        for (name, roff) in &generated {
            match std::fs::read_to_string(dir.join(name)) {
                // A Windows checkout may turn LF into CRLF.
                Ok(committed) if committed.replace("\r\n", "\n") == *roff => {}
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

    #[test]
    fn the_top_level_page_has_name_synopsis_and_every_visible_subcommand() {
        let pages = pages(crate::Cli::command());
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
        let mut expected = vec!["keenable".to_owned()];
        visible_paths(&crate::Cli::command(), "keenable", &mut expected);
        let expected: Vec<String> = expected.iter().map(|p| format!("{p}.1")).collect();
        let names: Vec<String> = pages(crate::Cli::command())
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        assert_eq!(names, expected);
        for name in [
            "keenable-search.1",
            "keenable-fetch.1",
            "keenable-monitors.1",
            "keenable-monitors-create.1",
            "keenable-config-set.1",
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
        for (name, roff) in pages(crate::Cli::command()) {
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

    #[test]
    fn adjust_fixes_the_title_drops_version_and_keeps_extra_verbatim() {
        let roff = ".TH x 1  x 1.0\n.SH NAME\nx\n.SH EXTRA\n  a  b\nc\n.SH VERSION\nv1.0\n.SH AUTHORS\nme\n";
        assert_eq!(
            adjust(roff, "x"),
            ".TH x 1 \"\" keenable \"Keenable CLI\"\n.SH NAME\nx\n.SH EXTRA\n.nf\n  a  b\nc\n.fi\n.SH AUTHORS\nme\n"
        );
        let last = ".TH x 1\n.SH EXTRA\nc\n.SH VERSION\nv1\n";
        assert_eq!(
            adjust(last, "x"),
            ".TH x 1 \"\" keenable \"Keenable CLI\"\n.SH EXTRA\n.nf\nc\n.fi\n"
        );
    }
}
