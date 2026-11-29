//! `-` as the search query or among the fetch URLs: read that input from
//! stdin. Runs after clap parsing and before any request; every failure is a
//! usage error (exit 2), printed by `main` the way clap prints its own.

use std::io::{BufRead, IsTerminal, Read};

use super::search::MAX_FETCH_URLS;

/// The argument that stands for stdin.
const STDIN_ARG: &str = "-";

#[derive(Debug, PartialEq)]
pub enum StdinArgError {
    /// stdin is a terminal: reading it would wait for typing. `what` names
    /// the input ("the query"), `tip` shows how to pipe it in.
    Terminal {
        what: &'static str,
        tip: &'static str,
    },
    /// stdin could not be read (e.g. it is not UTF-8).
    Unreadable(String),
    /// stdin held more than `MAX_STDIN_BYTES`.
    TooLarge,
    /// `keenable search -` with nothing but whitespace on stdin.
    EmptyQuery,
    /// `-` more than once among the fetch URLs.
    StdinTwice,
    /// No URL left after expanding `-`.
    NoUrls,
    /// A line that is not an absolute http(s) URL (`search::check_fetch_url`).
    BadUrl(String),
    /// More than `MAX_FETCH_URLS` URLs in argv.
    TooManyUrls(usize),
    /// More than `MAX_FETCH_URLS` once stdin's are added (reading stops at
    /// the first URL over the limit, so the total is not known).
    TooManyWithStdin,
}

impl std::fmt::Display for StdinArgError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Terminal { what, tip } => write!(
                f,
                "\"-\" reads {what} from stdin, but stdin is a terminal\n\n  tip: {tip}"
            ),
            Self::Unreadable(cause) => write!(f, "could not read stdin: {cause}"),
            Self::TooLarge => write!(
                f,
                "stdin is larger than {} KiB; a query or {MAX_FETCH_URLS} URLs fit well within that",
                MAX_STDIN_BYTES / 1024
            ),
            Self::EmptyQuery => f.write_str(
                "stdin held no query (empty or only whitespace); \
                 pipe in a non-empty query or pass it as an argument",
            ),
            Self::StdinTwice => f.write_str("\"-\" (read URLs from stdin) can be given only once"),
            Self::NoUrls => f.write_str(
                "no URLs to fetch: stdin held none \
                 (blank lines and lines starting with # are skipped)",
            ),
            Self::BadUrl(why) => write!(f, "{why} (read from stdin)"),
            Self::TooManyWithStdin => write!(
                f,
                "too many URLs: more than {MAX_FETCH_URLS} with the ones read from stdin, at most {MAX_FETCH_URLS} per call"
            ),
            Self::TooManyUrls(n) => {
                write!(f, "too many URLs: {n}, at most {MAX_FETCH_URLS} per call")
            }
        }
    }
}

/// `search -` on a terminal: what it reads, and how to pipe it in.
pub const SEARCH_TERMINAL: StdinArgError = StdinArgError::Terminal {
    what: "the query",
    tip: "pipe the query in: echo \"rust async\" | keenable search -",
};

/// `fetch -` on a terminal: what it reads, and how to pipe it in.
pub const FETCH_TERMINAL: StdinArgError = StdinArgError::Terminal {
    what: "URLs",
    tip: "pipe the URLs in, one per line: cat urls.txt | keenable fetch -",
};

/// Most stdin read for `-`: far above a query or 20 URLs, and a bound on
/// memory when the writer never stops.
pub const MAX_STDIN_BYTES: u64 = 1024 * 1024;

/// stdin to read from, refusing a terminal (with `on_terminal`) so `-`
/// never hangs waiting for typing.
pub fn open_stdin(
    on_terminal: StdinArgError,
) -> Result<std::io::StdinLock<'static>, StdinArgError> {
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        return Err(on_terminal);
    }
    Ok(stdin.lock())
}

/// All of stdin (for the query), refusing a terminal.
pub fn read_stdin(on_terminal: StdinArgError) -> Result<String, StdinArgError> {
    read_limited(open_stdin(on_terminal)?)
}

/// `input` as UTF-8, refusing more than `MAX_STDIN_BYTES` without reading
/// past that limit.
fn read_limited(input: impl Read) -> Result<String, StdinArgError> {
    let mut text = String::new();
    input
        .take(MAX_STDIN_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|e| StdinArgError::Unreadable(e.to_string()))?;
    if text.len() as u64 > MAX_STDIN_BYTES {
        return Err(StdinArgError::TooLarge);
    }
    Ok(text)
}

/// The meaningful lines of stdin: each trimmed, blank ones dropped. A
/// leading byte-order mark (files saved by Windows editors) is skipped.
fn nonblank_lines(text: &str) -> impl Iterator<Item = &str> {
    text.strip_prefix('\u{feff}')
        .unwrap_or(text)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
}

/// `keenable search -`: every line trimmed, blank lines dropped, the rest
/// joined with single spaces. `None` when nothing is left.
fn query_from_text(text: &str) -> Option<String> {
    let query = nonblank_lines(text).collect::<Vec<_>>().join(" ");
    (!query.is_empty()).then_some(query)
}

/// `keenable fetch -`: one URL per line, trimmed; blank lines and lines
/// starting with `#` (and a leading byte-order mark) are skipped. Read a
/// line at a time: past `room` URLs, or `MAX_STDIN_BYTES`, it stops at
/// once instead of waiting for the writer to finish.
fn urls_from_reader(mut input: impl BufRead, room: usize) -> Result<Vec<String>, StdinArgError> {
    let mut urls = Vec::new();
    let mut line = Vec::new();
    let mut total: u64 = 0;
    loop {
        line.clear();
        let n = (&mut input)
            .take(MAX_STDIN_BYTES + 1 - total)
            .read_until(b'\n', &mut line)
            .map_err(|e| StdinArgError::Unreadable(e.to_string()))?;
        if n == 0 {
            return Ok(urls);
        }
        let first = total == 0;
        total += n as u64;
        if total > MAX_STDIN_BYTES {
            return Err(StdinArgError::TooLarge);
        }
        let text = std::str::from_utf8(&line).map_err(|e| {
            StdinArgError::Unreadable(format!("stream did not contain valid UTF-8: {e}"))
        })?;
        let text = if first {
            text.strip_prefix('\u{feff}').unwrap_or(text)
        } else {
            text
        };
        let url = text.trim();
        if url.is_empty() || url.starts_with('#') {
            continue;
        }
        if urls.len() == room {
            return Err(StdinArgError::TooManyWithStdin);
        }
        super::search::check_fetch_url(url).map_err(StdinArgError::BadUrl)?;
        urls.push(url.to_string());
    }
}

/// Replace a `-` query with the query read from stdin. Any other query
/// stays as given and stdin is not read.
pub fn resolve_query(
    query: &mut String,
    read: impl FnOnce() -> Result<String, StdinArgError>,
) -> Result<(), StdinArgError> {
    if query != STDIN_ARG {
        return Ok(());
    }
    *query = query_from_text(&read()?).ok_or(StdinArgError::EmptyQuery)?;
    Ok(())
}

/// What argv alone shows about the fetch URLs: `-` at most once, and no
/// more than `MAX_FETCH_URLS` besides it. Checked before anything else
/// (the API URL, stdin), since it needs nothing but the arguments.
pub fn check_urls(urls: &[String]) -> Result<(), StdinArgError> {
    let dashes = urls.iter().filter(|a| *a == STDIN_ARG).count();
    if dashes > 1 {
        return Err(StdinArgError::StdinTwice);
    }
    match urls.len() - dashes {
        n if n > MAX_FETCH_URLS => Err(StdinArgError::TooManyUrls(n)),
        _ => Ok(()),
    }
}

/// Replace a single `-` among the fetch URLs, in its position, with the
/// URLs read from stdin. Without a `-` the URLs stay as given and stdin is
/// not read. The count (1 to `MAX_FETCH_URLS`) is checked here, after the
/// expansion, so `-` itself never takes a slot.
pub fn resolve_urls<R: BufRead>(
    urls: &mut Vec<String>,
    open: impl FnOnce() -> Result<R, StdinArgError>,
) -> Result<(), StdinArgError> {
    check_urls(urls)?;
    if let Some(pos) = urls.iter().position(|a| a == STDIN_ARG) {
        let room = MAX_FETCH_URLS - (urls.len() - 1);
        let read_urls = urls_from_reader(open()?, room)?;
        urls.splice(pos..=pos, read_urls);
    }
    if urls.is_empty() {
        return Err(StdinArgError::NoUrls);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn stdin(text: &str) -> impl FnOnce() -> Result<String, StdinArgError> + '_ {
        move || Ok(text.to_string())
    }

    /// `resolve_query` on a copy of `q`, returning the query it leaves.
    fn query(
        q: &str,
        read: impl FnOnce() -> Result<String, StdinArgError>,
    ) -> Result<String, StdinArgError> {
        let mut q = q.to_string();
        resolve_query(&mut q, read).map(|()| q)
    }

    /// `resolve_urls` on a copy of `list`, returning the URLs it leaves.
    fn urls(
        list: &[&str],
        read: impl FnOnce() -> Result<String, StdinArgError>,
    ) -> Result<Vec<String>, StdinArgError> {
        let mut urls = args(list);
        resolve_urls(&mut urls, || read().map(std::io::Cursor::new)).map(|()| urls)
    }

    /// `urls_from_reader` over `text`, with room for any number of URLs.
    fn urls_from_text(text: &str) -> Vec<String> {
        urls_from_reader(text.as_bytes(), usize::MAX).unwrap()
    }

    fn never_read() -> Result<String, StdinArgError> {
        panic!("stdin must not be read without a \"-\"")
    }

    #[test]
    fn query_is_trimmed_and_its_lines_joined_by_one_space() {
        assert_eq!(
            query_from_text("rust async\n").as_deref(),
            Some("rust async")
        );
        assert_eq!(
            query_from_text("  rust\r\n\r\n  async  runtime \n\n").as_deref(),
            Some("rust async  runtime")
        );
        assert_eq!(query_from_text("\tone\ttwo\t").as_deref(), Some("one\ttwo"));
        for blank in ["", "\n", "  \r\n\t\n  "] {
            assert_eq!(query_from_text(blank), None, "{blank:?}");
        }
    }

    #[test]
    fn url_lines_skip_blanks_and_comments_and_are_trimmed() {
        let text = "# my list\r\nhttps://a.com\r\n\r\n   https://b.com  \n\t\n  # indented comment\nhttps://c.com#frag\nhttps://d.com";
        assert_eq!(
            urls_from_text(text),
            args(&[
                "https://a.com",
                "https://b.com",
                "https://c.com#frag",
                "https://d.com"
            ])
        );
        assert!(urls_from_text("").is_empty());
        assert!(urls_from_text("\n# only a comment\n   \n").is_empty());
    }

    #[test]
    fn query_without_dash_is_kept_and_stdin_is_not_read() {
        for q in ["rust", " - ", "--"] {
            assert_eq!(query(q, never_read).unwrap(), q);
        }
    }

    #[test]
    fn dash_query_reads_stdin_and_refuses_an_empty_one() {
        assert_eq!(query("-", stdin("rust\nasync\n")).unwrap(), "rust async");
        assert_eq!(query("-", stdin(" \n\n")), Err(StdinArgError::EmptyQuery));
        assert_eq!(query("-", || Err(SEARCH_TERMINAL)), Err(SEARCH_TERMINAL));
    }

    #[test]
    fn urls_without_dash_are_kept_and_stdin_is_not_read() {
        let list = ["https://a.com", "https://b.com"];
        assert_eq!(urls(&list, never_read).unwrap(), args(&list));
    }

    #[test]
    fn dash_is_replaced_by_the_stdin_urls_in_its_position() {
        assert_eq!(
            urls(
                &["https://a.com", "-", "https://z.com"],
                stdin("https://b.com\nhttps://c.com\n"),
            )
            .unwrap(),
            args(&[
                "https://a.com",
                "https://b.com",
                "https://c.com",
                "https://z.com"
            ])
        );
        assert_eq!(
            urls(&["-"], stdin("https://b.com")).unwrap(),
            args(&["https://b.com"])
        );
        // stdin empty, but argv still holds a URL: that one is fetched.
        assert_eq!(
            urls(&["https://a.com", "-"], stdin("\n# none\n")).unwrap(),
            args(&["https://a.com"])
        );
    }

    #[test]
    fn dash_twice_is_refused_before_reading_stdin() {
        assert_eq!(
            urls(&["-", "https://a.com", "-"], never_read),
            Err(StdinArgError::StdinTwice)
        );
    }

    #[test]
    fn expanded_url_count_must_be_1_to_the_limit() {
        assert_eq!(urls(&["-"], stdin("")), Err(StdinArgError::NoUrls));
        let lines = |n: usize| {
            (0..n)
                .map(|i| format!("https://example.com/{i}\n"))
                .collect::<String>()
        };
        let max = lines(MAX_FETCH_URLS);
        assert_eq!(urls(&["-"], stdin(&max)).unwrap().len(), MAX_FETCH_URLS);
        let over = lines(MAX_FETCH_URLS + 1);
        assert_eq!(
            urls(&["-"], stdin(&over)),
            Err(StdinArgError::TooManyWithStdin)
        );
        // argv URLs count toward the limit too.
        assert_eq!(
            urls(&["https://a.com", "-"], stdin(&max)),
            Err(StdinArgError::TooManyWithStdin)
        );
    }

    /// Endless `https://example.com/\n` lines, counting the bytes read.
    struct EndlessUrls(usize);

    impl Read for EndlessUrls {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let line = b"https://example.com/\n";
            let n = buf.len().min(line.len());
            buf[..n].copy_from_slice(&line[..n]);
            self.0 += n;
            Ok(n)
        }
    }

    #[test]
    fn reading_stops_at_the_first_url_over_the_limit() {
        let mut input = std::io::BufReader::with_capacity(64, EndlessUrls(0));
        assert_eq!(
            urls_from_reader(&mut input, MAX_FETCH_URLS),
            Err(StdinArgError::TooManyWithStdin)
        );
        // 21 lines of 21 bytes, plus at most one buffer of read-ahead.
        assert!(input.get_ref().0 <= 21 * 21 + 64, "{}", input.get_ref().0);
    }

    #[test]
    fn a_stdin_line_that_is_not_a_url_is_refused() {
        let err = urls_from_reader(&b"https://a.com\n# note\nnot a url\n"[..], MAX_FETCH_URLS)
            .unwrap_err();
        assert!(
            matches!(&err, StdinArgError::BadUrl(why) if why.contains("\"not a url\"")),
            "{err:?}"
        );
        assert!(err.to_string().ends_with("(read from stdin)"));
    }

    #[test]
    fn url_input_is_capped_at_the_byte_limit() {
        let comment = format!("#{}\n", "x".repeat(MAX_STDIN_BYTES as usize));
        assert_eq!(
            urls_from_reader(comment.as_bytes(), MAX_FETCH_URLS),
            Err(StdinArgError::TooLarge)
        );
        assert!(matches!(
            urls_from_reader(&b"https://a.com\n\xff\n"[..], MAX_FETCH_URLS),
            Err(StdinArgError::Unreadable(_))
        ));
    }

    #[test]
    fn dash_takes_no_slot_of_the_limit() {
        let argv: Vec<String> = (0..MAX_FETCH_URLS)
            .map(|i| format!("https://example.com/{i}"))
            .collect();
        let mut with_dash: Vec<&str> = argv.iter().map(String::as_str).collect();
        with_dash.push("-");
        assert_eq!(
            urls(&with_dash, stdin("# nothing more\n")).unwrap().len(),
            MAX_FETCH_URLS
        );
        with_dash.insert(0, "https://example.org");
        assert_eq!(
            urls(&with_dash, never_read),
            Err(StdinArgError::TooManyUrls(MAX_FETCH_URLS + 1))
        );
    }

    #[test]
    fn too_many_argv_urls_are_refused_without_a_dash() {
        let argv: Vec<String> = (0..=MAX_FETCH_URLS)
            .map(|i| format!("https://example.com/{i}"))
            .collect();
        let list: Vec<&str> = argv.iter().map(String::as_str).collect();
        assert_eq!(
            urls(&list, never_read),
            Err(StdinArgError::TooManyUrls(MAX_FETCH_URLS + 1))
        );
    }

    #[test]
    fn a_leading_byte_order_mark_is_skipped() {
        assert_eq!(
            urls_from_text("\u{feff}# list\r\nhttps://a.com\r\n"),
            args(&["https://a.com"])
        );
        assert_eq!(
            urls_from_text("\u{feff}https://a.com\n"),
            args(&["https://a.com"])
        );
        assert_eq!(query_from_text("\u{feff}rust\n").as_deref(), Some("rust"));
    }

    #[test]
    fn stdin_is_read_up_to_the_byte_limit() {
        let limit = MAX_STDIN_BYTES as usize;
        let at_limit = "a".repeat(limit);
        assert_eq!(read_limited(at_limit.as_bytes()).unwrap().len(), limit);
        let over = "a".repeat(limit + 1);
        assert_eq!(read_limited(over.as_bytes()), Err(StdinArgError::TooLarge));
        // An endless writer is cut off at the limit, not read to the end.
        assert_eq!(
            read_limited(std::io::repeat(b'a')),
            Err(StdinArgError::TooLarge)
        );
        assert!(matches!(
            read_limited(&[0xff, 0xfe][..]),
            Err(StdinArgError::Unreadable(_))
        ));
    }

    #[test]
    fn messages_name_the_fix_and_the_limit() {
        assert!(
            StdinArgError::EmptyQuery
                .to_string()
                .contains("pipe in a non-empty query or pass it as an argument")
        );
        assert!(
            StdinArgError::TooManyUrls(21)
                .to_string()
                .contains("at most 20")
        );
        assert_eq!(
            FETCH_TERMINAL.to_string(),
            "\"-\" reads URLs from stdin, but stdin is a terminal\n\n  \
             tip: pipe the URLs in, one per line: cat urls.txt | keenable fetch -"
        );
        assert_eq!(
            SEARCH_TERMINAL.to_string(),
            "\"-\" reads the query from stdin, but stdin is a terminal\n\n  \
             tip: pipe the query in: echo \"rust async\" | keenable search -"
        );
    }
}
