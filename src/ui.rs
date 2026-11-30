//! Shared terminal UI helpers for consistent CLI output styling.
//!
//! Design: completed steps render as dimmed+strikethrough, the final
//! result stands out in color, and 👀 marks command headers.
//!
//! All output is word-wrapped so continuation lines align with the text
//! start position, keeping paragraphs clean at any terminal width.

use colored::{ColoredString, Colorize};
use std::cell::Cell;
use std::io::IsTerminal;
use std::sync::atomic::{AtomicBool, Ordering};

const EYES: &str = "👀";

// ── Quiet mode (`-q`) ───────────────────────────────────────────────

/// `-q` / `--quiet` of search, fetch and monitors: set once in `main`,
/// never for the management commands.
static QUIET: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// Depth of `loud` calls on this thread: inside one, quiet is off.
    static LOUD: Cell<u32> = const { Cell::new(0) };
}

/// Turn quiet mode on or off. Quiet drops stderr noise only: the pretty
/// `header`, `warning` / `warning_line`, `hint`, `info` and `gap`. Errors
/// (`error`, `error_line`, the `sub_*` lines under them), stdout and
/// prompts are never quiet; text that must never be lost (an error's
/// hints, the one-time webhook secret) goes through `loud`.
pub fn set_quiet(on: bool) {
    QUIET.store(on, Ordering::Relaxed);
}

/// Whether noise is dropped right now (quiet on, and not inside `loud`).
pub fn quiet() -> bool {
    QUIET.load(Ordering::Relaxed) && LOUD.with(Cell::get) == 0
}

/// Run `f` with quiet mode off on this thread: for the hints and notes
/// that belong to an error, the `-v` report, and the webhook secret.
/// `f` is synchronous, so the thread-local depth can't leak to other tasks.
pub fn loud<R>(f: impl FnOnce() -> R) -> R {
    struct Restore;
    impl Drop for Restore {
        fn drop(&mut self) {
            LOUD.with(|d| d.set(d.get() - 1));
        }
    }
    LOUD.with(|d| d.set(d.get() + 1));
    let _restore = Restore;
    f()
}

/// An empty line on stderr between pretty blocks; dropped by quiet mode,
/// with the notes it separates.
pub fn gap() {
    if !quiet() {
        eprintln!();
    }
}

// ── TERM=dumb ───────────────────────────────────────────────────────

/// Whether `TERM` and `CLICOLOR_FORCE` ask for plain output: `TERM=dumb`,
/// unless `CLICOLOR_FORCE` forces colour (set and not "0", the `colored`
/// crate's own rule).
fn plain_terminal_for(term: Option<&str>, clicolor_force: Option<&str>) -> bool {
    term == Some("dumb") && clicolor_force.is_none_or(|v| v == "0")
}

fn env_str(name: &str) -> Option<String> {
    std::env::var_os(name).map(|v| v.to_string_lossy().into_owned())
}

/// `plain_terminal_for` of this process's environment.
fn plain_terminal() -> bool {
    static PLAIN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *PLAIN.get_or_init(|| {
        plain_terminal_for(
            env_str("TERM").as_deref(),
            env_str("CLICOLOR_FORCE").as_deref(),
        )
    })
}

/// `TERM=dumb`: a terminal that can't move the cursor (Emacs shells, some
/// CI logs). Checked for cursor movement whatever `CLICOLOR_FORCE` says.
fn dumb_terminal() -> bool {
    std::env::var_os("TERM").is_some_and(|t| t == "dumb")
}

/// Call once at the start of `main`: under `TERM=dumb` (without a forcing
/// `CLICOLOR_FORCE`) no styling on stderr or stdout. The `colored` crate
/// (2.x) reads only `CLICOLOR`, `CLICOLOR_FORCE`, `NO_COLOR` and whether
/// stdout is a terminal, not `TERM`, so its override is set here.
pub fn apply_term_env() {
    if plain_terminal() {
        colored::control::set_override(false);
    }
}

/// Whether cursor-movement escapes may go to stderr: a terminal that
/// understands them (not `TERM=dumb`).
fn cursor_escapes() -> bool {
    std::io::stderr().is_terminal() && !dumb_terminal()
}

// ── Terminal width ─────────────────────────────────────────────────

fn terminal_width() -> usize {
    terminal_size::terminal_size()
        .map(|(w, _)| w.0 as usize)
        .unwrap_or(80)
}

// ── Word wrapping ──────────────────────────────────────────────────

/// Display width of `s`, skipping ANSI escape sequences — messages often
/// embed colored spans (e.g. `"keenable login".cyan()`) whose escape bytes
/// must not count as columns or lines wrap far short of the terminal edge.
fn visible_len(s: &str) -> usize {
    strip_ansi(s).chars().count()
}

/// Word-wrap `text` to fit within `width` display columns.
fn word_wrap(text: &str, width: usize) -> Vec<String> {
    if width == 0 || text.is_empty() {
        return vec![text.to_string()];
    }
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut current_len = 0;
    for word in text.split_whitespace() {
        let word_len = visible_len(word);
        if current.is_empty() {
            current = word.to_string();
            current_len = word_len;
        } else if current_len + 1 + word_len <= width {
            current.push(' ');
            current.push_str(word);
            current_len += 1 + word_len;
        } else {
            lines.push(current);
            current = word.to_string();
            current_len = word_len;
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// Print wrapped text with a displayed prefix; continuation lines are
/// indented to align with where the first line's text starts.
/// Returns the number of terminal lines printed.
fn print_wrapped(
    prefix: impl std::fmt::Display,
    msg: &str,
    style: impl Fn(&str) -> ColoredString,
) -> usize {
    let prefix = prefix.to_string();
    // prefix may start with a leading newline (ui::hint) — measure the last line
    let cont_width = visible_len(prefix.rsplit('\n').next().unwrap_or(""));
    // +2 margin accounts for emoji icons that may render as 2 display columns,
    // ensuring our word-wrap fires before the terminal's native line break.
    let text_width = terminal_width().saturating_sub(cont_width + 2);
    let lines = word_wrap(msg, text_width);
    let cont = " ".repeat(cont_width);

    let mut printed = prefix.matches('\n').count();
    if let Some((first, rest)) = lines.split_first() {
        eprintln!("{}{}", prefix, style(first));
        printed += 1;
        for line in rest {
            eprintln!("{}{}", cont, style(line));
            printed += 1;
        }
    }
    printed
}

// ── Cursor helpers ─────────────────────────────────────────────────

/// Save the current cursor position (DEC private mode). No-op when stderr
/// is not a terminal, or under `TERM=dumb` — the escapes would just litter
/// the output.
pub fn save_cursor() {
    if cursor_escapes() {
        eprint!("\x1b7");
    }
}

/// Restore the saved cursor position and clear everything below it.
pub fn restore_and_clear() {
    if cursor_escapes() {
        eprint!("\x1b8\x1b[J");
    }
}

// ── Top-level steps ─────────────────────────────────────────────────

/// Print a branded command header: `👀 message` (not in quiet mode).
pub fn header(msg: &str) {
    if quiet() {
        return;
    }
    eprintln!("\n{}  {}\n", EYES, msg.bold());
}

/// Print a completed intermediate step (dimmed + strikethrough).
pub fn step_done(msg: &str) {
    print_wrapped(format!("   {}  ", "✓".dimmed()), msg, |s| {
        s.dimmed().strikethrough()
    });
}

/// Print an in-progress step (shows a spinner-like marker).
/// Returns the number of lines printed, for `step_done_replace`.
pub fn step(msg: &str) -> usize {
    print_wrapped(format!("   {}  ", "…".dimmed()), msg, |s| s.dimmed())
}

/// Replace the last `step()` output (which printed `lines` lines) with a
/// completed step. Moves the cursor up relatively — unlike DEC save/restore,
/// this stays correct if the terminal scrolled during a long wait.
pub fn step_done_replace(msg: &str, lines: usize) {
    if cursor_escapes() && lines > 0 {
        eprint!("\x1b[{}A\x1b[J", lines);
    }
    step_done(msg);
}

/// Print the final success line (green, bold).
pub fn success(msg: &str) {
    print_wrapped(format!("   {}  ", "✓".green().bold()), msg, |s| s.green());
}

/// Print a failure line (red).
pub fn error(msg: &str) {
    print_wrapped(format!("   {}  ", "✗".red().bold()), msg, |s| s.red());
}

/// `msg` on one line: control characters (line breaks, escape sequences the
/// API text might carry) become spaces and runs of whitespace collapse, so
/// the result never spans lines or restyles the terminal.
pub fn one_line(msg: &str) -> String {
    msg.chars()
        .filter(|c| !is_bidi_control(*c))
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Text from the API or a web page, safe to print in pretty mode: control
/// characters (escape sequences that restyle the terminal, rewrite its title
/// or write the clipboard) and bidirectional overrides (which reorder what
/// is shown) are dropped. Line breaks and tabs stay.
pub fn printable(text: &str) -> String {
    text.chars()
        .filter(|&c| matches!(c, '\n' | '\t') || !(c.is_control() || is_bidi_control(c)))
        .collect()
}

/// `printable` hint text with each command in backticks colored, e.g.
/// "Run `keenable login`".
pub fn color_commands(text: &str) -> String {
    let text = printable(text);
    let mut out = String::new();
    for (i, part) in text.split('`').enumerate() {
        if i % 2 == 1 {
            out.push_str(&format!("{}", part.cyan()));
        } else {
            out.push_str(part);
        }
    }
    out
}

/// Bidirectional embedding, override and isolate controls: they are not
/// control characters to Unicode, but they reorder what the terminal shows.
fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}' | '\u{061c}')
}

/// Write machine output to stdout. A reader that went away (`| head`, a
/// closed pipe) is not an error: the rest is dropped and the command ends
/// with its own exit code, instead of Rust's broken-pipe panic (exit 101).
/// Any other write failure (a full disk, an I/O error) exits 1, so a script
/// never takes truncated output for success.
pub fn stdout(text: &str) {
    stdout_open(text);
}

/// Set once a write to stdout found the reader gone (`stdout_open`).
static STDOUT_CLOSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether an earlier write to stdout found the reader gone (`| head`, a
/// closed pipe), so a command producing more output, such as a batch that
/// would send more billed requests, can stop.
pub fn stdout_closed() -> bool {
    STDOUT_CLOSED.load(std::sync::atomic::Ordering::Relaxed)
}

/// `stdout`, telling whether the reader is still there: false once it went
/// away, so a long stream of output can stop early.
pub fn stdout_open(text: &str) -> bool {
    match write_or_drop(&mut std::io::stdout().lock(), text) {
        Ok(open) => {
            if !open {
                STDOUT_CLOSED.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            open
        }
        Err(e) => {
            error_line(&format!("could not write output: {e}"));
            std::process::exit(1);
        }
    }
}

// ── Pretty result text on stdout ────────────────────────────────────

/// Whether pretty lines on stdout may carry ANSI styling: only when stdout
/// is a terminal, `NO_COLOR` is unset (or empty) and `TERM` is not `dumb`
/// (unless `CLICOLOR_FORCE` forces colour). The `colored` crate
/// already turns styling off when stdout is not a terminal; this also
/// covers `CLICOLOR_FORCE`, so `-p | cat` and `-p > file` never get escape
/// bytes on stdout. Styling on stderr is left to `colored` as before.
fn stdout_styled() -> bool {
    static STYLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *STYLED.get_or_init(|| {
        std::io::stdout().is_terminal()
            && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
            && !plain_terminal()
    })
}

/// `text` without ANSI escape sequences: CSI (`ESC [`, up to its final byte
/// in `@`..=`~`), OSC (`ESC ]`, up to BEL or `ESC \`), and any other `ESC x`
/// pair. Borrowed when there is no escape to strip.
fn strip_ansi(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains('\x1b') {
        return text.into();
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match chars.next() {
            // CSI: parameters and intermediates, then one final byte.
            Some('[') => {
                for c in chars.by_ref() {
                    if ('\x40'..='\x7e').contains(&c) {
                        break;
                    }
                }
            }
            // OSC: up to BEL, or the string terminator `ESC \`.
            Some(']') => {
                while let Some(c) = chars.next() {
                    if c == '\x07' {
                        break;
                    }
                    if c == '\x1b' && chars.peek() == Some(&'\\') {
                        chars.next();
                        break;
                    }
                }
            }
            // Any other `ESC x` pair goes with its ESC.
            _ => {}
        }
    }
    out.into()
}

/// Print pretty result text (a search result, a fetched page, a monitor) on
/// stdout, followed by a newline, so `-p > file` keeps the results. Styling
/// stays only when stdout is a terminal (see `stdout_styled`). Text from the
/// API or a web page must already have gone through `printable` /
/// `one_line`. Headers, warnings, hints and errors stay on stderr. Use
/// `outln!` for one formatted line, `out_indented` for a block.
pub fn out(text: &str) {
    let text = if stdout_styled() {
        text.into()
    } else {
        strip_ansi(text)
    };
    stdout(&format!("{text}\n"));
}

/// Print each line of `text` with `indent` before it, as one write (a long
/// fetched page is one write, not one per line). Prints nothing for empty
/// `text`.
pub fn out_indented(text: &str, indent: &str) {
    if text.is_empty() {
        return;
    }
    let mut block = String::with_capacity(text.len() + indent.len() * 64);
    for (i, line) in text.lines().enumerate() {
        if i > 0 {
            block.push('\n');
        }
        block.push_str(indent);
        block.push_str(line);
    }
    out(&block);
}

/// Write `text`; Ok(false) when the reader went away (broken pipe).
fn write_or_drop(out: &mut impl std::io::Write, text: &str) -> std::io::Result<bool> {
    match out.write_all(text.as_bytes()).and_then(|_| out.flush()) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(false),
        Err(e) => Err(e),
    }
}

/// Print `error: <msg>` to stderr as exactly one unstyled line, never
/// wrapped: the summary YAML mode adds for scripts that read stderr.
pub fn error_line(msg: &str) {
    eprintln!("error: {}", one_line(msg));
}

/// YAML-mode stderr warning for scripts: `warning: …`, one line, unstyled
/// (not in quiet mode).
pub fn warning_line(msg: &str) {
    if quiet() {
        return;
    }
    eprintln!("warning: {}", one_line(msg));
}

/// Print a warning line (yellow; not in quiet mode).
pub fn warning(msg: &str) {
    if quiet() {
        return;
    }
    print_wrapped(format!("   {}  ", "⚠".yellow()), msg, |s| s.yellow());
}

/// Print a hint / next-step line (not in quiet mode: an error's hints go
/// through `loud`).
pub fn hint(msg: &str) {
    if quiet() {
        return;
    }
    print_wrapped("\n    ", msg, |s| s.dimmed());
}

/// Print an indented info line (not in quiet mode).
pub fn info(msg: &str) {
    if quiet() {
        return;
    }
    print_wrapped("    ", msg, |s| s.normal());
}

// ── Sub-steps (one extra indent level) ──────────────────────────────

/// Print a completed sub-step (dimmed + strikethrough, extra indent).
pub fn sub_done(msg: &str) {
    print_wrapped(format!("      - {}  ", "✓".dimmed()), msg, |s| {
        s.dimmed().strikethrough()
    });
}

/// Print a sub-step success (green, extra indent).
pub fn sub_success(msg: &str) {
    print_wrapped(format!("      - {}  ", "✓".green()), msg, |s| s.green());
}

/// Print a sub-step error (red, extra indent).
pub fn sub_error(msg: &str) {
    print_wrapped(format!("      - {}  ", "✗".red().bold()), msg, |s| {
        s.red()
    });
}

/// Print a sub-step warning (yellow, extra indent).
pub fn sub_warning(msg: &str) {
    print_wrapped(format!("      - {}  ", "⚠".yellow()), msg, |s| s.yellow());
}

/// Print a sub-step info line (extra indent).
pub fn sub_info(msg: &str) {
    print_wrapped("      - ", msg, |s| s.normal());
}

/// Print a dimmed sub-step hint with warning icon (extra indent).
pub fn sub_hint(msg: &str) {
    print_wrapped(format!("      - {}  ", "⚠".yellow()), msg, |s| s.dimmed());
}

// ── Section labels ──────────────────────────────────────────────────

/// Print a section label (bold, same indent as steps).
pub fn label(msg: &str) {
    eprintln!("\n   {}", msg.bold());
}

#[cfg(test)]
mod quiet_and_term_tests {
    use super::*;

    #[test]
    fn quiet_is_off_inside_loud_and_back_on_after() {
        // Thread-local depth: this test's thread only.
        set_quiet(true);
        assert!(quiet());
        loud(|| {
            assert!(!quiet());
            loud(|| assert!(!quiet()));
            assert!(!quiet());
        });
        assert!(quiet());
        let caught = std::panic::catch_unwind(|| loud(|| panic!("boom")));
        assert!(caught.is_err());
        assert!(quiet(), "a panic inside loud must not leave quiet off");
        set_quiet(false);
        assert!(!quiet());
    }

    #[test]
    fn term_dumb_means_plain_unless_clicolor_force_forces_colour() {
        assert!(plain_terminal_for(Some("dumb"), None));
        assert!(plain_terminal_for(Some("dumb"), Some("0")));
        assert!(!plain_terminal_for(Some("dumb"), Some("1")));
        // colored counts any value but "0", an empty one too, as forcing.
        assert!(!plain_terminal_for(Some("dumb"), Some("")));
        assert!(!plain_terminal_for(Some("xterm-256color"), None));
        assert!(!plain_terminal_for(None, None));
    }
}

#[cfg(test)]
mod one_line_tests {
    use super::one_line;

    #[test]
    fn one_line_collapses_line_breaks_however_long_the_message() {
        let msg = format!("first line\nsecond\r\n\tline {}", "x".repeat(500));
        let line = one_line(&msg);
        assert!(!line.contains('\n') && !line.contains('\r'), "{line}");
        assert!(line.starts_with("first line second line xxx"));
    }

    #[test]
    fn writing_to_a_closed_reader_does_not_panic() {
        struct Closed;
        impl std::io::Write for Closed {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
        }
        assert!(!super::write_or_drop(&mut Closed, "results: []\n").unwrap());
        let mut buf = Vec::new();
        assert!(super::write_or_drop(&mut buf, "ok\n").unwrap());
        assert_eq!(buf, b"ok\n");
    }

    #[test]
    fn other_write_errors_are_reported() {
        struct Full;
        impl std::io::Write for Full {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("No space left on device"))
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        assert!(super::write_or_drop(&mut Full, "results: []\n").is_err());
    }

    #[test]
    fn printable_drops_escapes_and_bidi_overrides_but_keeps_layout() {
        let page = "Title\u{1b}]0;pwned\u{7}\n\tline \u{9b}2J\u{202e}txt.exe\u{2066}";
        assert_eq!(super::printable(page), "Title]0;pwned\n\tline 2Jtxt.exe");
        assert_eq!(super::printable("plain ünïcode 👀"), "plain ünïcode 👀");
    }

    #[test]
    fn strip_ansi_ends_csi_at_any_final_byte_and_drops_osc() {
        // `~` is a CSI final byte: the text after it stays.
        assert_eq!(super::strip_ansi("\u{1b}[200~hello"), "hello");
        assert_eq!(super::strip_ansi("a\u{1b}]0;title\u{7}b"), "ab");
        assert_eq!(super::strip_ansi("a\u{1b}]8;;https://x\u{1b}\\b"), "ab");
        assert_eq!(super::visible_len("\u{1b}[200~hello"), 5);
    }

    #[test]
    fn strip_ansi_removes_styling_and_keeps_text() {
        let styled = "\u{1b}[1mTitle\u{1b}[0m \u{1b}[36mhttps://a.com\u{1b}[0m \u{1b}7x";
        assert_eq!(super::strip_ansi(styled), "Title https://a.com x");
        assert_eq!(super::strip_ansi("plain ünïcode 👀"), "plain ünïcode 👀");
        assert_eq!(super::strip_ansi("cut \u{1b}"), "cut ");
    }

    #[test]
    fn one_line_drops_bidi_controls() {
        let url = "https://example.com/\u{202e}gnp.exe\u{2066}x\u{200f}";
        assert_eq!(one_line(url), "https://example.com/gnp.exex");
    }

    #[test]
    fn one_line_drops_terminal_escape_sequences() {
        let line = one_line("bad \u{1b}[31mred\u{1b}[0m \u{7}bell \u{9b}2J");
        assert!(!line.chars().any(char::is_control), "{line:?}");
        assert_eq!(line, "bad [31mred [0m bell 2J");
    }
}
