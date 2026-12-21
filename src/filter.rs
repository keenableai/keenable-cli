//! `--fields` and `--jq`: trim the JSON output of `search`, `fetch` and
//! `monitors` before it is printed.
//!
//! `--fields a,b` keeps only those keys in each result item (or in the
//! answer itself when it is a single object); the other top-level keys of a
//! list answer stay as sent. `--jq EXPR` then runs a jq filter (the pure-Rust
//! jaq interpreter) over that JSON and prints each output on its own line:
//! strings raw, everything else as compact JSON. Both imply `--json`.
//!
//! The filter is compiled when the flags are parsed, before any request, so
//! a typo never costs a request. Neither flag touches error output: an API
//! error prints the same JSON error object as `--json`.

use std::borrow::Cow;
use std::io::IsTerminal;
use std::sync::{Arc, OnceLock};

use jaq_core::load::{Arena, File, Loader};
use jaq_core::{Compiler, Ctx, Vars, data, unwrap_valr};
use jaq_json::Val;
use serde_json::{Map, Value};

use crate::output::{Output, print_machine};
use crate::ui;

/// What `--fields` and `--jq` asked for.
#[derive(Debug, Default, Clone)]
pub struct Selection {
    /// Keys to keep in each item, in the order asked, without repeats.
    pub fields: Vec<String>,
    /// A jq filter that compiled when the flags were parsed.
    pub jq: Option<Jq>,
}

/// A `--jq` filter, compiled once when the flags are parsed.
#[derive(Clone)]
pub struct Jq {
    code: String,
    filter: Arc<Filter>,
}

impl Jq {
    /// The expression as given.
    #[cfg(test)]
    pub fn code(&self) -> &str {
        &self.code
    }
}

impl std::fmt::Debug for Jq {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Jq").field(&self.code).finish()
    }
}

impl Selection {
    pub fn new(fields: Vec<String>, jq: Option<Jq>) -> Self {
        let mut unique: Vec<String> = Vec::with_capacity(fields.len());
        for field in fields {
            if !unique.contains(&field) {
                unique.push(field);
            }
        }
        Self { fields: unique, jq }
    }

    /// Neither flag was given: output stays exactly as `--json` / YAML.
    pub fn is_empty(&self) -> bool {
        self.fields.is_empty() && self.jq.is_none()
    }
}

static SELECTION: OnceLock<Selection> = OnceLock::new();

/// Record the flags for this run (once, from `main`, before any request).
pub fn install(selection: Selection) {
    if !selection.is_empty() {
        let _ = SELECTION.set(selection);
    }
}

/// The flags recorded for this run, if any were given.
pub fn installed() -> Option<&'static Selection> {
    SELECTION.get()
}

/// Where the result items of an answer are, for `--fields`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// A list answer: each element of this top-level array is an item; the
    /// other top-level keys (`query`, `usage`, `next_cursor`, …) stay.
    Items(&'static str),
    /// A multi-URL fetch: `Items("results")`, except that a failed
    /// `{url, error}` entry is kept whole, since errors are never filtered.
    Pages,
    /// The answer itself is the one item (a page, a monitor, a run).
    Object,
}

impl Shape {
    /// The key of the item list and whether failed entries stay whole;
    /// None when the answer is one object.
    fn list(self) -> Option<(&'static str, bool)> {
        match self {
            Self::Items(key) => Some((key, false)),
            Self::Pages => Some(("results", true)),
            Self::Object => None,
        }
    }
}

/// clap value parser for one `--fields` entry (clap splits on commas):
/// surrounding spaces are dropped; an empty name is a usage error.
pub fn parse_field(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err("empty field name (use --fields title,url)".into());
    }
    Ok(name.to_string())
}

/// clap value parser for `--jq`: the compiled filter, else the jaq error (a
/// usage error, exit 2, before any request).
pub fn parse_jq(code: &str) -> Result<Jq, String> {
    let filter = compile(code)?;
    Ok(Jq {
        code: code.to_string(),
        filter: Arc::new(filter),
    })
}

type Filter = jaq_core::compile::Filter<jaq_core::Native<data::JustLut<Val>>>;

fn compile(code: &str) -> Result<Filter, String> {
    let defs = jaq_core::defs()
        .chain(jaq_std::defs())
        .chain(jaq_json::defs());
    let funs = jaq_core::funs()
        .chain(jaq_std::funs())
        .chain(jaq_json::funs());
    let loader = Loader::new(defs);
    let arena = Arena::default();
    let modules = loader
        .load(&arena, File { code, path: () })
        .map_err(|errs| load_errors(code, errs))?;
    // `import "f" as $x`: data files are not read, so refuse it here
    // instead of running the filter without `$x`.
    jaq_core::load::import(&modules, |_| {
        Err("importing data files is not supported in --jq".to_string())
    })
    .map_err(|errs| load_errors(code, errs))?;
    Compiler::default()
        .with_funs(funs)
        .compile(modules)
        .map_err(|errs| {
            let msgs: Vec<String> = errs
                .into_iter()
                .flat_map(|(_, undefined)| undefined)
                .map(|(name, kind)| {
                    format!(
                        "undefined {} `{name}` at {}",
                        kind.as_str(),
                        position(code, name)
                    )
                })
                .collect();
            msgs.join("; ")
        })
}

/// One line per lex/parse error, with the character position it was found at.
fn load_errors(code: &str, errs: jaq_core::load::Errors<&str, ()>) -> String {
    use jaq_core::load::Error;
    let mut msgs = Vec::new();
    for (_, err) in errs {
        match err {
            Error::Io(items) => {
                msgs.extend(items.into_iter().map(|(path, e)| format!("{path}: {e}")))
            }
            Error::Lex(items) => msgs.extend(items.into_iter().map(|(expect, at)| {
                format!("expected {} at {}", expect.as_str(), position(code, at))
            })),
            Error::Parse(items) => msgs.extend(items.into_iter().map(|(expect, at)| {
                let found = if at.is_empty() {
                    "end of input".to_string()
                } else {
                    format!("`{at}`")
                };
                format!(
                    "expected {}, found {found} at {}",
                    expect.as_str(),
                    position(code, at)
                )
            })),
        }
    }
    msgs.join("; ")
}

/// "character N" (1-based) of `part`, a slice of `code`.
fn position(code: &str, part: &str) -> String {
    let start = part.as_ptr() as usize;
    let base = code.as_ptr() as usize;
    if start < base || start > base + code.len() {
        return "unknown position".into();
    }
    let offset = start - base;
    format!("character {}", code[..offset].chars().count() + 1)
}

/// A failed fetch entry `{url, error}`: errors are never filtered, so
/// `Shape::Pages` keeps it whole.
fn is_failure(item: &Value) -> bool {
    item.get("error").is_some()
}

/// Keep only `fields` in `item` (an object), in the order asked. Keys the
/// item lacks are skipped, never added as null.
fn select_keys(item: &Value, fields: &[String]) -> Value {
    let Some(obj) = item.as_object() else {
        return item.clone();
    };
    let mut kept = Map::new();
    for field in fields {
        if let Some(v) = obj.get(field) {
            kept.insert(field.clone(), v.clone());
        }
    }
    Value::Object(kept)
}

/// `data` with `--fields` applied for `shape`, plus the requested fields
/// that no item has (when there is at least one item to look at).
pub fn select_fields<'a>(
    data: &'a Value,
    shape: Shape,
    fields: &[String],
) -> (Cow<'a, Value>, Vec<String>) {
    if fields.is_empty() {
        return (Cow::Borrowed(data), Vec::new());
    }
    let (out, items): (Value, Vec<&Value>) = match shape.list() {
        None => (
            select_keys(data, fields),
            data.is_object().then_some(data).into_iter().collect(),
        ),
        Some((key, keep_failures)) => {
            let list = data
                .as_object()
                .and_then(|obj| Some((obj, obj.get(key)?.as_array()?)));
            match list {
                Some((obj, items)) => {
                    let out = obj
                        .iter()
                        .map(|(k, v)| {
                            let v = if k == key {
                                Value::Array(
                                    items
                                        .iter()
                                        .map(|i| {
                                            if keep_failures && is_failure(i) {
                                                i.clone()
                                            } else {
                                                select_keys(i, fields)
                                            }
                                        })
                                        .collect(),
                                )
                            } else {
                                v.clone()
                            };
                            (k.clone(), v)
                        })
                        .collect();
                    (
                        Value::Object(out),
                        items.iter().filter(|i| i.is_object()).collect(),
                    )
                }
                None => (data.clone(), Vec::new()),
            }
        }
    };
    let missing = if items.is_empty() {
        Vec::new()
    } else {
        fields
            .iter()
            .filter(|f| !items.iter().any(|i| i.get(f.as_str()).is_some()))
            .cloned()
            .collect()
    };
    (Cow::Owned(out), missing)
}

/// Append `v` to `out` as compact JSON. Numbers keep jaq's exact digits
/// (big integers too); NaN becomes `null` and ±Infinity ±`f64::MAX`, as jq
/// prints them; byte strings become text. A value JSON can't hold (an
/// object key that is not a string) is an error, so the output is always
/// valid JSON.
fn write_json(v: &Val, out: &mut String) -> Result<(), String> {
    use jaq_json::Num;
    use std::fmt::Write;
    match v {
        Val::Null => out.push_str("null"),
        Val::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Val::Num(Num::Float(x)) if x.is_nan() => out.push_str("null"),
        Val::Num(Num::Float(x)) => {
            let x = if x.is_finite() {
                *x
            } else {
                f64::MAX.copysign(*x)
            };
            out.push_str(&serde_json::to_string(&x).map_err(|e| e.to_string())?);
        }
        // Int, BigInt and Dec print as their exact JSON number tokens.
        Val::Num(n) => write!(out, "{n}").map_err(|e| e.to_string())?,
        Val::TStr(b) | Val::BStr(b) => push_json_string(&String::from_utf8_lossy(b), out),
        Val::Arr(a) => {
            out.push('[');
            for (i, item) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_json(item, out)?;
            }
            out.push(']');
        }
        Val::Obj(o) => {
            out.push('{');
            let mut seen = std::collections::HashSet::new();
            for (i, (k, v)) in o.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                let (Val::TStr(key) | Val::BStr(key)) = k else {
                    return Err(format!(
                        "cannot print an object with the key {k} as JSON (keys must be strings)"
                    ));
                };
                // A byte-string key and a text key with the same bytes, or
                // keys that differ only in invalid UTF-8, print alike: JSON
                // readers would keep one of them.
                let key = String::from_utf8_lossy(key);
                if !seen.insert(key.clone()) {
                    return Err(format!(
                        "cannot print an object with two keys that both read {key:?} as JSON"
                    ));
                }
                push_json_string(&key, out);
                out.push(':');
                write_json(v, out)?;
            }
            out.push('}');
        }
    }
    Ok(())
}

/// `text` as a JSON string literal.
fn push_json_string(text: &str, out: &mut String) {
    out.push_str(&serde_json::Value::from(text).to_string());
}

/// One jq output as a line: a string raw (control characters dropped when
/// it goes to a terminal), anything else as compact JSON.
fn jq_line(v: &Val, terminal: bool) -> Result<String, String> {
    let mut line = match v {
        Val::TStr(b) | Val::BStr(b) => {
            let text = String::from_utf8_lossy(b);
            if terminal {
                ui::printable(&text)
            } else {
                text.into_owned()
            }
        }
        other => {
            let mut json = String::new();
            write_json(other, &mut json)?;
            crate::output::one_line_json(&json)
        }
    };
    line.push('\n');
    Ok(line)
}

/// Run the jq filter over `input`, handing each output line to `emit` as
/// soon as it is produced; `emit` returns false to stop (the reader went
/// away). A runtime error ends the run with its message.
pub fn run_jq(
    jq: &Jq,
    input: &Value,
    terminal: bool,
    mut emit: impl FnMut(&str) -> bool,
) -> Result<(), String> {
    let filter = &jq.filter;
    let input: Val =
        serde::Deserialize::deserialize(input).map_err(|e: serde_json::Error| e.to_string())?;
    let ctx = Ctx::<data::JustLut<Val>>::new(&filter.lut, Vars::new([]));
    for value in filter.id.run((ctx, input)).map(unwrap_valr) {
        let line = jq_line(&value.map_err(|e| e.to_string())?, terminal)?;
        if !emit(&line) {
            break;
        }
    }
    Ok(())
}

/// Print a successful answer with the installed `--fields` / `--jq`: the
/// output on stdout. A jq runtime error prints the lines produced before it,
/// then `error: jq: …` on stderr, and exits 1. A field no result has (a typo
/// a script must not miss) prints `error: field "x" is not in any result`
/// after the output, which is still printed since the call was made, and
/// exits 2, as for any invalid argument. When both happen (often the typo
/// is why the filter failed), both lines are printed, the jq error first,
/// and the exit is 2: the typo is the cause to fix.
pub fn print(data: &Value, shape: Shape, selection: &Selection) {
    let (selected, missing) = select_fields(data, shape, &selection.fields);
    let jq_error = print_selected(&selected, selection);
    if let Some(err) = &jq_error {
        ui::error_line(&format!("jq: {err}"));
    }
    for field in &missing {
        ui::error_line(&format!("field \"{field}\" is not in any result"));
    }
    if let Some(code) = exit_code(jq_error.is_some(), !missing.is_empty()) {
        std::process::exit(code);
    }
}

/// The exit code after printing: a missing field (2) wins over a jq runtime
/// error (1), since the typo is usually why the filter failed.
fn exit_code(jq_failed: bool, field_missing: bool) -> Option<i32> {
    if field_missing {
        Some(2)
    } else if jq_failed {
        Some(1)
    } else {
        None
    }
}

/// Write the selection to stdout; a jq runtime error is returned, after the
/// lines produced before it.
fn print_selected(selected: &Value, selection: &Selection) -> Option<String> {
    match &selection.jq {
        None => {
            print_machine(selected, Output::Json);
            None
        }
        Some(jq) => {
            let terminal = std::io::stdout().is_terminal();
            run_jq(jq, selected, terminal, ui::stdout_open).err()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fields(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    /// The lines a filter prints (not to a terminal), or the lines before
    /// its runtime error and the error.
    fn run_jq(code: &str, input: &Value) -> Result<String, (String, String)> {
        run_jq_to(code, input, false)
    }

    fn run_jq_to(code: &str, input: &Value, terminal: bool) -> Result<String, (String, String)> {
        let mut text = String::new();
        let result = super::run_jq(&parse_jq(code).unwrap(), input, terminal, |line| {
            text.push_str(line);
            true
        });
        match result {
            Ok(()) => Ok(text),
            Err(e) => Err((text, e)),
        }
    }

    fn select(data: &Value, shape: Shape, fields: &[String]) -> (Value, Vec<String>) {
        let (out, missing) = select_fields(data, shape, fields);
        (out.into_owned(), missing)
    }

    fn search() -> Value {
        json!({
            "query": "rust async",
            "results": [
                {"url": "https://a.example", "title": "A", "snippet": "s", "score": 0.5},
                {"url": "https://b.example", "title": "B", "published_at": null}
            ],
            "usage": {"credits_remaining": 41.25}
        })
    }

    #[test]
    fn items_keep_only_the_named_keys_and_other_top_level_keys_stay() {
        let (out, missing) = select(
            &search(),
            Shape::Items("results"),
            &fields(&["url", "title"]),
        );
        assert_eq!(
            out,
            json!({
                "query": "rust async",
                "results": [
                    {"url": "https://a.example", "title": "A"},
                    {"url": "https://b.example", "title": "B"}
                ],
                "usage": {"credits_remaining": 41.25}
            })
        );
        assert!(missing.is_empty());
    }

    #[test]
    fn keys_follow_the_order_asked() {
        let (out, _) = select(
            &search(),
            Shape::Items("results"),
            &fields(&["title", "url"]),
        );
        let keys: Vec<&String> = out["results"][0].as_object().unwrap().keys().collect();
        assert_eq!(keys, ["title", "url"]);
    }

    #[test]
    fn a_field_some_item_has_is_not_missing_and_is_never_added_as_null() {
        let (out, missing) = select(
            &search(),
            Shape::Items("results"),
            &fields(&["score", "published_at", "nope"]),
        );
        assert_eq!(out["results"][0], json!({"score": 0.5}));
        assert_eq!(out["results"][1], json!({"published_at": null}));
        assert_eq!(missing, ["nope"]);
    }

    #[test]
    fn a_missing_field_wins_over_a_jq_error() {
        assert_eq!(exit_code(true, true), Some(2));
        assert_eq!(exit_code(false, true), Some(2));
        assert_eq!(exit_code(true, false), Some(1));
        assert_eq!(exit_code(false, false), None);
    }

    #[test]
    fn no_items_means_no_missing_field_error() {
        let data = json!({"query": "q", "results": []});
        let (out, missing) = select(&data, Shape::Items("results"), &fields(&["x"]));
        assert_eq!(out, data);
        assert!(missing.is_empty());
    }

    #[test]
    fn object_shape_filters_the_object_itself() {
        let page =
            json!({"url": "https://e.example", "title": "E", "content": "body", "usage": {}});
        let (out, missing) = select(&page, Shape::Object, &fields(&["url", "missing"]));
        assert_eq!(out, json!({"url": "https://e.example"}));
        assert_eq!(missing, ["missing"]);
    }

    #[test]
    fn several_pages_filter_each_page_and_keep_failed_entries_whole() {
        let failed = json!({"url": "https://b.example", "error": {"code": "page_not_found"}});
        let data = json!({"results": [
            {"url": "https://a.example", "content": "a", "title": "A"},
            failed.clone()
        ]});
        let (out, missing) = select(&data, Shape::Pages, &fields(&["url", "title"]));
        assert_eq!(
            out,
            json!({"results": [{"url": "https://a.example", "title": "A"}, failed]})
        );
        assert!(missing.is_empty());
        // `error` is printed (the failed entry), so it is not "missing".
        let (_, missing) = select(&data, Shape::Pages, &fields(&["url", "error"]));
        assert!(missing.is_empty());
    }

    #[test]
    fn other_lists_filter_items_that_carry_an_error_key_too() {
        // A failed monitor run is a record like any other, not a failure
        // of the call.
        let data = json!({"data": [
            {"id": "run_1", "status": "ok"},
            {"id": "run_2", "status": "failed", "error": {"message": "boom"}}
        ]});
        let (out, _) = select(&data, Shape::Items("data"), &fields(&["id"]));
        assert_eq!(out, json!({"data": [{"id": "run_1"}, {"id": "run_2"}]}));
    }

    #[test]
    fn monitor_lists_filter_each_element_of_data() {
        let data =
            json!({"data": [{"id": "mon_1", "name": "n", "query": "q"}], "next_cursor": "c"});
        let (out, _) = select(&data, Shape::Items("data"), &fields(&["id"]));
        assert_eq!(out, json!({"data": [{"id": "mon_1"}], "next_cursor": "c"}));
    }

    #[test]
    fn duplicate_fields_count_once() {
        let s = Selection::new(fields(&["url", "title", "url"]), None);
        assert_eq!(s.fields, ["url", "title"]);
        assert!(!s.is_empty());
        assert!(Selection::new(vec![], None).is_empty());
    }

    #[test]
    fn empty_field_names_are_rejected_and_spaces_trimmed() {
        assert_eq!(parse_field(" title ").unwrap(), "title");
        assert!(parse_field("").is_err());
        assert!(parse_field("  ").is_err());
    }

    #[test]
    fn jq_prints_strings_raw_and_other_values_as_compact_json() {
        let text = run_jq(".results[].url", &search()).unwrap();
        assert_eq!(text, "https://a.example\nhttps://b.example\n");
        let text = run_jq(
            "(.results[0] | {title, score}), .usage.credits_remaining, null, true, [1,2]",
            &search(),
        )
        .unwrap();
        assert_eq!(
            text,
            "{\"title\":\"A\",\"score\":0.5}\n41.25\nnull\ntrue\n[1,2]\n"
        );
    }

    #[test]
    fn jq_prints_non_finite_numbers_as_json_like_jq() {
        let text = run_jq("nan, infinite, -infinite", &search()).unwrap();
        assert_eq!(
            text,
            "null\n1.7976931348623157e+308\n-1.7976931348623157e+308\n"
        );
        let text = run_jq("[nan, {a: infinite}], 1.5", &search()).unwrap();
        assert_eq!(text, "[null,{\"a\":1.7976931348623157e+308}]\n1.5\n");
        for line in run_jq("nan, infinite, -infinite, [nan]", &search())
            .unwrap()
            .lines()
        {
            serde_json::from_str::<Value>(line).unwrap();
        }
    }

    #[test]
    fn jq_output_that_is_not_json_is_a_runtime_error() {
        let (text, err) = run_jq("1, {(0): 1}", &search()).unwrap_err();
        assert_eq!(text, "1\n");
        assert!(err.contains("keys must be strings"), "{err}");
        let text = run_jq("{a: (\"x\" | tobytes)}, ([\"y\" | tobytes])", &search()).unwrap();
        assert_eq!(text, "{\"a\":\"x\"}\n[\"y\"]\n");
        for line in text.lines() {
            serde_json::from_str::<Value>(line).unwrap();
        }
    }

    #[test]
    fn jq_numbers_keep_their_exact_digits() {
        let text = run_jq(
            "18446744073709551616 + 1, [18446744073709551617], {n: -9223372036854775809}",
            &search(),
        )
        .unwrap();
        assert_eq!(
            text,
            "18446744073709551617\n[18446744073709551617]\n{\"n\":-9223372036854775809}\n"
        );
        let input = json!({"big": u64::MAX, "neg": i64::MIN});
        assert_eq!(
            run_jq(".big, .neg", &input).unwrap(),
            format!("{}\n{}\n", u64::MAX, i64::MIN)
        );
    }

    #[test]
    fn jq_keys_that_print_alike_are_a_runtime_error() {
        // Bytes 0xff and 0xfe are distinct keys that both print as U+FFFD.
        let code = "{([255] | tobytes): 1, ([254] | tobytes): 2}";
        let (text, err) = run_jq(code, &search()).unwrap_err();
        assert_eq!(text, "");
        assert!(err.contains("two keys"), "{err}");
    }

    #[test]
    fn jq_json_strings_are_escaped() {
        let page = json!({"s": "a\"b\\c\u{1b}d\u{2028}"});
        let text = run_jq("[.s]", &page).unwrap();
        assert_eq!(text, "[\"a\\\"b\\\\c\\u001bd\\u2028\"]\n");
        assert_eq!(
            serde_json::from_str::<Value>(&text).unwrap(),
            json!([page["s"]])
        );
    }

    #[test]
    fn jq_raw_strings_lose_control_characters_only_on_a_terminal() {
        let page = json!({"s": "a\u{1b}]52;c;cHduZWQ=\u{7}b\u{202e}c\td"});
        assert_eq!(
            run_jq_to(".s", &page, true).unwrap(),
            "a]52;c;cHduZWQ=bc\td\n"
        );
        assert_eq!(
            run_jq_to(".s", &page, false).unwrap(),
            "a\u{1b}]52;c;cHduZWQ=\u{7}b\u{202e}c\td\n"
        );
        // JSON output escapes control characters itself.
        assert_eq!(
            run_jq_to("[.s]", &page, true).unwrap(),
            run_jq("[.s]", &page).unwrap()
        );
    }

    #[test]
    fn jq_output_streams_and_stops_when_the_reader_goes_away() {
        let jq = parse_jq("range(0; 1000000000)").unwrap();
        let mut seen = Vec::new();
        super::run_jq(&jq, &json!(null), false, |line| {
            seen.push(line.to_string());
            seen.len() < 3
        })
        .unwrap();
        assert_eq!(seen, ["0\n", "1\n", "2\n"]);
    }

    #[test]
    fn jq_keeps_unicode_and_newlines_in_raw_strings() {
        let text = run_jq(".s", &json!({"s": "Grüße\nzwei"})).unwrap();
        assert_eq!(text, "Grüße\nzwei\n");
    }

    #[test]
    fn jq_std_functions_are_available() {
        let text = run_jq(
            "[.results[] | select(.title | test(\"^A\"))] | length",
            &search(),
        )
        .unwrap();
        assert_eq!(text, "1\n");
    }

    #[test]
    fn jq_with_no_output_prints_nothing() {
        assert_eq!(run_jq("empty", &search()).unwrap(), "");
    }

    #[test]
    fn jq_runtime_error_keeps_earlier_lines() {
        let (text, err) = run_jq(".query, (.query | keys)", &search()).unwrap_err();
        assert_eq!(text, "rust async\n");
        assert!(!err.is_empty());
    }

    #[test]
    fn jq_compile_errors_say_what_is_wrong() {
        let err = parse_jq(".results[").unwrap_err();
        assert!(err.contains("expected"), "{err}");
        let err = parse_jq("nosuchfn").unwrap_err();
        assert!(err.contains("undefined"), "{err}");
        assert!(err.contains("nosuchfn"), "{err}");
        assert_eq!(parse_jq(".results[].url").unwrap().code(), ".results[].url");
    }

    #[test]
    fn jq_imports_are_refused_when_parsed() {
        for code in [
            "import \"data\" as $d; $d",
            "include \"lib\"; .",
            "import \"lib\" as lib; .",
        ] {
            let err = parse_jq(code)
                .err()
                .unwrap_or_else(|| panic!("{code} compiled"));
            assert!(!err.is_empty(), "{code}");
        }
        let err = parse_jq("import \"data\" as $d; $d").err().unwrap();
        assert!(err.contains("not supported"), "{err}");
    }

    #[test]
    fn fields_apply_before_jq() {
        let (selected, _) = select(&search(), Shape::Items("results"), &fields(&["title"]));
        let text = run_jq(".results[0] | keys", &selected).unwrap();
        assert_eq!(text, "[\"title\"]\n");
    }
}
