//! Shared IDE definitions and config helpers used by `configure-mcp` and `reset`.

use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};

use crate::constants::DEFAULT_API_BASE_URL;

// ── Known conflicting search MCP server names ───────────────────────

pub const CONFLICTING_NAMES: &[&str] = &[
    "brave-search",
    "tavily",
    "bing",
    "exa",
    "perplexity",
    "serper",
    "firecrawl",
    "browserbase",
];

/// URLs that indicate a Keenable-related MCP entry (prod or test).
pub const KEENABLE_URLS: &[&str] = &["api.keenable.ai", "api-test.keenable.ai"];

/// Claude Code built-in tools that overlap with Keenable.
pub const CLAUDE_CODE_STANDARD_TOOLS: &[&str] = &["WebSearch", "WebFetch"];

/// OpenCode built-in tools that overlap with Keenable.
pub const OPENCODE_STANDARD_TOOLS: &[&str] = &["websearch"];

// ── IDE definitions ─────────────────────────────────────────────────

/// How the MCP entry should be serialised in the IDE config file.
pub enum McpEntryStyle {
    /// Direct HTTP entry: `{ "url_key": "...", "headers": {...}, "type"?: "..." }`
    Http {
        url_key: &'static str,
        transport_type: Option<&'static str>,
    },
    /// TOML-based config (Codex CLI): `[mcp_servers.name] url = "..." `
    Toml,
}

pub struct IDEDef {
    pub name: &'static str,
    /// CLI flag name (e.g. "claude-code", "cursor").
    pub flag: &'static str,
    pub config_path: PathBuf,
    /// Top-level key holding MCP servers ("mcpServers", "servers", "context_servers").
    pub servers_key: &'static str,
    /// How the MCP entry is represented in this IDE's config.
    pub entry_style: McpEntryStyle,
    /// Whether this IDE has standard tools that can be disabled via config.
    pub has_standard_tools: bool,
    /// Path whose existence indicates the IDE is installed. When `None`,
    /// detection falls back to "parent dir of config_path exists".
    pub detect_path: Option<PathBuf>,
}

pub fn all_ides() -> Vec<IDEDef> {
    let home = crate::config::require_home_dir();

    vec![
        IDEDef {
            name: "Claude Code",
            flag: "claude-code",
            config_path: home.join(".claude.json"),
            servers_key: "mcpServers",
            entry_style: McpEntryStyle::Http {
                url_key: "url",
                transport_type: Some("http"),
            },
            has_standard_tools: true,
            // config_path's parent is $HOME, which always exists — without
            // this, Claude Code is "detected" on every machine.
            detect_path: Some(home.join(".claude")),
        },
        IDEDef {
            name: "Cursor",
            flag: "cursor",
            config_path: home.join(".cursor/mcp.json"),
            servers_key: "mcpServers",
            entry_style: McpEntryStyle::Http {
                url_key: "url",
                transport_type: Some("streamable-http"),
            },
            has_standard_tools: false,
            detect_path: None,
        },
        IDEDef {
            name: "Windsurf",
            flag: "windsurf",
            config_path: home.join(".codeium/windsurf/mcp_config.json"),
            servers_key: "mcpServers",
            entry_style: McpEntryStyle::Http {
                url_key: "serverUrl",
                transport_type: None,
            },
            has_standard_tools: false,
            detect_path: None,
        },
        IDEDef {
            name: "Devin Desktop",
            flag: "devin",
            config_path: home.join(".config/devin/mcp_config.json"),
            servers_key: "mcpServers",
            entry_style: McpEntryStyle::Http {
                url_key: "url",
                transport_type: None,
            },
            has_standard_tools: false,
            detect_path: None,
        },
        IDEDef {
            name: "Codex",
            flag: "codex",
            config_path: home.join(".codex/config.toml"),
            servers_key: "mcp_servers",
            entry_style: McpEntryStyle::Toml,
            has_standard_tools: false,
            detect_path: None,
        },
        IDEDef {
            name: "OpenCode",
            flag: "opencode",
            config_path: home.join(".config/opencode/opencode.json"),
            servers_key: "mcp",
            entry_style: McpEntryStyle::Http {
                url_key: "url",
                transport_type: Some("remote"),
            },
            has_standard_tools: true,
            detect_path: None,
        },
    ]
}

/// Check if an IDE is "detected" — its detect_path (or the config file's
/// parent directory) exists.
pub fn is_detected(ide: &IDEDef) -> bool {
    if let Some(p) = &ide.detect_path {
        return p.exists() || ide.config_path.exists();
    }
    ide.config_path.parent().is_some_and(|p| p.exists())
}

// ── Config helpers ──────────────────────────────────────────────────

fn is_toml(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()) == Some("toml")
}

/// Read an IDE config file. Missing file reads as an empty object; a file
/// that exists but can't be read or parsed is an `Err` — callers that write
/// the config back MUST NOT proceed on `Err`, or they would replace the
/// user's entire file with just the keenable entry.
pub fn read_config(path: &PathBuf) -> Result<Value, String> {
    // Only a file that is not there reads as empty: one that can't be
    // looked up (no permission on its directory) is an error, not a
    // missing file.
    let content = match fs::read_to_string(path) {
        Ok(content) => content,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(json!({})),
        Err(e) => return Err(format!("cannot read: {}", e)),
    };
    let value: Value = if is_toml(path) {
        // Not the parser's Display: it quotes the offending line, which
        // can be the one holding the API key.
        let toml_val: toml::Value =
            toml::from_str(&content).map_err(|e| toml_error(&content, &e))?;
        serde_json::to_value(&toml_val).map_err(|e| format!("invalid TOML: {}", e))?
    } else {
        serde_json::from_str(&content).map_err(|e| format!("invalid JSON: {}", e))?
    };
    if !value.is_object() {
        return Err("root is not an object".to_string());
    }
    Ok(value)
}

/// A TOML parse error without the source text: the message and the line.
fn toml_error(content: &str, e: &toml::de::Error) -> String {
    let message = e.message().trim_end_matches('\n');
    match e.span() {
        Some(span) => {
            let before = content.get(..span.start).unwrap_or(content);
            let line = before.matches('\n').count() + 1;
            format!("invalid TOML at line {line}: {message}")
        }
        None => format!("invalid TOML: {message}"),
    }
}

/// Lenient read for status display only — invalid configs read as empty.
pub fn read_config_lenient(path: &PathBuf) -> Value {
    read_config(path).unwrap_or_else(|_| json!({}))
}

/// True when some object in the config has an `X-API-Key` field, the header
/// every client entry uses for a key. Checked on the parsed structure, so a
/// comment or another value that merely mentions the header doesn't count.
fn holds_api_key(config: &Value) -> bool {
    match config {
        Value::Object(map) => map
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("X-API-Key") || holds_api_key(v)),
        Value::Array(items) => items.iter().any(holds_api_key),
        _ => false,
    }
}

pub fn write_config(path: &PathBuf, config: &Value) -> Result<(), std::io::Error> {
    let content = if is_toml(path) {
        toml_patch(path, config)?
    } else {
        serde_json::to_string_pretty(config).map_err(std::io::Error::other)?
    };
    // Atomic: a crash mid-write must not leave a truncated config
    // (e.g. ~/.claude.json holds all of Claude Code's state). A config that
    // holds an API key is written owner-only, like ~/.keenable/config.json.
    crate::config::atomic_write(path, &content, holds_api_key(config))
}

/// Render `desired` as TOML by minimally patching the existing file.
/// A full JSON→TOML re-serialization would destroy comments and formatting
/// and turn datetime literals into strings (hand-maintained
/// ~/.codex/config.toml); instead, subtrees whose JSON form is unchanged
/// keep their original text and only changed/removed keys are rewritten.
fn toml_patch(path: &PathBuf, desired: &Value) -> Result<String, std::io::Error> {
    let original_text = if path.exists() {
        fs::read_to_string(path)?
    } else {
        String::new()
    };
    let mut doc: toml_edit::DocumentMut = original_text
        .parse()
        .map_err(|e| std::io::Error::other(format!("invalid TOML: {}", e)))?;
    // JSON view of the original for change detection — must be the same
    // conversion `read_config` used to produce `desired`.
    let original_json: Value = toml::from_str::<toml::Table>(&original_text)
        .ok()
        .and_then(|t| serde_json::to_value(&t).ok())
        .unwrap_or_else(|| json!({}));

    let empty = serde_json::Map::new();
    sync_toml_table(
        doc.as_table_mut(),
        original_json.as_object(),
        desired.as_object().unwrap_or(&empty),
    );
    Ok(doc.to_string())
}

fn sync_toml_table(
    table: &mut toml_edit::Table,
    original: Option<&serde_json::Map<String, Value>>,
    desired: &serde_json::Map<String, Value>,
) {
    let existing: Vec<String> = table.iter().map(|(k, _)| k.to_string()).collect();
    for k in existing {
        if !desired.contains_key(&k) {
            table.remove(&k);
        }
    }
    for (k, dv) in desired {
        let ov = original.and_then(|o| o.get(k));
        if ov == Some(dv) {
            continue; // unchanged — keep original formatting verbatim
        }
        // Descend into existing tables so sibling entries keep their text.
        let descend = matches!(table.get(k), Some(toml_edit::Item::Table(_))) && dv.is_object();
        if descend {
            if let Some(toml_edit::Item::Table(t)) = table.get_mut(k) {
                sync_toml_table(t, ov.and_then(|v| v.as_object()), dv.as_object().unwrap());
            }
        } else {
            let mut item = json_to_toml_item(dv);
            // A scalar replaced by a scalar keeps its comments and spacing
            // (`web_search = "live" # why` keeps `# why`).
            if let (Some(toml_edit::Item::Value(old)), toml_edit::Item::Value(new)) =
                (table.get(k), &mut item)
                && !matches!(
                    old,
                    toml_edit::Value::InlineTable(_) | toml_edit::Value::Array(_)
                )
                && !matches!(
                    new,
                    toml_edit::Value::InlineTable(_) | toml_edit::Value::Array(_)
                )
            {
                *new.decor_mut() = old.decor().clone();
            }
            table.insert(k, item);
        }
    }
}

fn json_to_toml_item(v: &Value) -> toml_edit::Item {
    match v {
        Value::Object(map) => {
            let mut t = toml_edit::Table::new();
            for (k, val) in map {
                t.insert(k, json_to_toml_item(val));
            }
            toml_edit::Item::Table(t)
        }
        other => toml_edit::Item::Value(json_to_toml_value(other)),
    }
}

fn json_to_toml_value(v: &Value) -> toml_edit::Value {
    match v {
        Value::String(s) => s.as_str().into(),
        Value::Bool(b) => (*b).into(),
        Value::Number(n) => match n.as_i64() {
            Some(i) => i.into(),
            None => n.as_f64().unwrap_or(0.0).into(),
        },
        Value::Array(arr) => {
            let mut a = toml_edit::Array::new();
            for x in arr {
                a.push(json_to_toml_value(x));
            }
            toml_edit::Value::Array(a)
        }
        Value::Object(map) => {
            let mut t = toml_edit::InlineTable::new();
            for (k, val) in map {
                t.insert(k, json_to_toml_value(val));
            }
            toml_edit::Value::InlineTable(t)
        }
        // TOML has no null; our entries never produce one.
        Value::Null => "".into(),
    }
}

/// The production MCP endpoint written into client configs. Always the
/// production base: a KEENABLE_API_URL override is never persisted.
pub fn mcp_url() -> String {
    format!("{}/mcp", DEFAULT_API_BASE_URL)
}

/// The keyless MCP endpoint, which publishes no OAuth discovery.
pub fn mcp_public_url() -> String {
    format!("{}/mcp-public", DEFAULT_API_BASE_URL)
}

/// Clients that get /mcp-public when no key is stored: /mcp publishes OAuth
/// discovery, which can make them start a browser sign-in.
fn keyless_uses_public_endpoint(ide: &IDEDef) -> bool {
    matches!(ide.flag, "codex" | "devin")
}

pub fn build_keenable_entry(ide: &IDEDef, api_key: Option<&str>) -> Value {
    let mcp_url = if api_key.is_none() && keyless_uses_public_endpoint(ide) {
        mcp_public_url()
    } else {
        mcp_url()
    };
    match &ide.entry_style {
        McpEntryStyle::Http {
            url_key,
            transport_type,
        } => {
            let mut entry = json!({ *url_key: mcp_url });
            if let Some(key) = api_key {
                entry["headers"] = json!({ "X-API-Key": key });
            }
            if let Some(transport) = transport_type {
                entry["type"] = json!(*transport);
            }
            entry
        }
        McpEntryStyle::Toml => {
            let mut entry = json!({ "url": mcp_url });
            if let Some(key) = api_key {
                entry["http_headers"] = json!({ "X-API-Key": key });
            }
            entry
        }
    }
}

/// Extract URL from a server entry, checking all known URL keys and mcp-remote args.
pub fn extract_url(entry: &Value) -> Option<String> {
    if let Some(url) = entry["url"]
        .as_str()
        .or_else(|| entry["serverUrl"].as_str())
    {
        return Some(url.to_string());
    }
    if let Some(args) = entry["args"].as_array() {
        let first_arg = args.first().and_then(|v| v.as_str()).unwrap_or("");
        // Legacy npx mcp-remote format
        if first_arg == "mcp-remote"
            && let Some(url) = args.get(1).and_then(|v| v.as_str())
        {
            return Some(url.to_string());
        }
    }
    None
}

/// Check if a URL points to Keenable (prod or test).
/// True when the URL's host is a Keenable API host. Compares the parsed host,
/// so a URL that only contains the name (`api.keenable.ai.example.com`, a
/// query string) doesn't match.
pub fn is_keenable_url(url: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return false;
    };
    let Some(host) = parsed.host_str() else {
        return false;
    };
    KEENABLE_URLS.iter().any(|k| host.eq_ignore_ascii_case(k))
}

/// Check if a server name is a known conflicting search server.
pub fn is_conflicting_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    CONFLICTING_NAMES.iter().any(|c| lower.contains(c))
}

/// Extract the API key from a Keenable MCP entry's headers or mcp-remote args.
pub fn extract_entry_api_key(entry: &Value) -> Option<String> {
    // HTTP header names are case-insensitive: so is the lookup.
    let header = |headers: &Value| {
        headers
            .as_object()?
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("X-API-Key"))?
            .1
            .as_str()
            .map(String::from)
    };
    if let Some(key) = header(&entry["headers"]).or_else(|| header(&entry["http_headers"])) {
        return Some(key);
    }
    if let Some(args) = entry["args"].as_array() {
        for (i, arg) in args.iter().enumerate() {
            // Legacy npx mcp-remote format: --header X-API-Key:<KEY>
            if arg.as_str() == Some("--header")
                && let Some(header_val) = args.get(i + 1).and_then(|v| v.as_str())
                && let Some((name, key)) = header_val.split_once(':')
                && name.eq_ignore_ascii_case("X-API-Key")
            {
                return Some(key.to_string());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_toml_parse_error_never_quotes_the_file() {
        let path = std::env::temp_dir().join(format!(
            "keenable-ide-toml-{}-{:?}.toml",
            std::process::id(),
            std::thread::current().id()
        ));
        fs::write(
            &path,
            "[mcp_servers.keenable]\nurl = \"u\"\n[mcp_servers.keenable.http_headers]\nX-API-Key = keen_SENTINEL123\"\n",
        )
        .unwrap();
        let err = read_config(&path).unwrap_err();
        fs::remove_file(&path).ok();
        assert!(err.starts_with("invalid TOML at line 4: "), "{err}");
        assert!(!err.contains("SENTINEL"), "{err}");
    }

    fn ide(flag: &str) -> IDEDef {
        all_ides().into_iter().find(|i| i.flag == flag).unwrap()
    }

    #[test]
    fn http_entry_shape_per_ide() {
        let url = format!("{}/mcp", DEFAULT_API_BASE_URL);

        // Cursor: HTTP with streamable-http transport; no key → no headers.
        let cur = build_keenable_entry(&ide("cursor"), None);
        assert_eq!(cur["url"], json!(url));
        assert_eq!(cur["type"], json!("streamable-http"));
        assert!(cur.get("headers").is_none());

        // With a key, it lands in the X-API-Key header.
        let cur_keyed = build_keenable_entry(&ide("cursor"), Some("keen_x"));
        assert_eq!(cur_keyed["headers"]["X-API-Key"], json!("keen_x"));

        // Claude Code uses the "http" transport type.
        assert_eq!(
            build_keenable_entry(&ide("claude-code"), None)["type"],
            json!("http")
        );
    }

    #[test]
    fn devin_entry_uses_url_key_and_no_transport_type() {
        let devin = ide("devin");
        assert_eq!(devin.name, "Devin Desktop");
        assert_eq!(devin.servers_key, "mcpServers");
        assert!(
            devin
                .config_path
                .ends_with(Path::new(".config/devin/mcp_config.json"))
        );

        let keyless = build_keenable_entry(&devin, None);
        assert_eq!(keyless, json!({ "url": mcp_public_url() }));
        assert!(is_keenable_url(&extract_url(&keyless).unwrap()));

        let keyed = build_keenable_entry(&devin, Some("keen_x"));
        assert_eq!(keyed["url"], json!(mcp_url()));
        assert_eq!(keyed["headers"]["X-API-Key"], json!("keen_x"));
        assert!(keyed.get("type").is_none());
        assert!(keyed.get("serverUrl").is_none());

        assert!(is_keenable_url(&extract_url(&keyed).unwrap()));
        assert_eq!(extract_entry_api_key(&keyed).as_deref(), Some("keen_x"));
    }

    #[test]
    fn windsurf_keeps_legacy_path_and_server_url() {
        let ws = ide("windsurf");
        assert!(
            ws.config_path
                .ends_with(Path::new(".codeium/windsurf/mcp_config.json"))
        );
        let entry = build_keenable_entry(&ws, Some("keen_x"));
        assert_eq!(entry["serverUrl"], json!(mcp_url()));
        assert!(entry.get("url").is_none());
        assert!(entry.get("type").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn config_with_api_key_is_written_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("keenable-mode-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();

        let keyed = dir.join("keyed.json");
        std::fs::write(&keyed, "{}").unwrap();
        std::fs::set_permissions(&keyed, std::fs::Permissions::from_mode(0o644)).unwrap();
        let config = json!({ "mcpServers": { "keenable": { "url": mcp_url(), "headers": { "X-API-Key": "keen_x" } } } });
        write_config(&keyed, &config).unwrap();
        let mode = std::fs::metadata(&keyed).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);

        let keyless = dir.join("keyless.json");
        std::fs::write(&keyless, "{}").unwrap();
        std::fs::set_permissions(&keyless, std::fs::Permissions::from_mode(0o644)).unwrap();
        write_config(
            &keyless,
            &json!({ "mcpServers": { "keenable": { "url": mcp_public_url() } } }),
        )
        .unwrap();
        let mode = std::fs::metadata(&keyless).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o644);

        // A mention of the header in a value is not a key.
        let mention = dir.join("mention.json");
        std::fs::write(&mention, "{}").unwrap();
        std::fs::set_permissions(&mention, std::fs::Permissions::from_mode(0o644)).unwrap();
        write_config(
            &mention,
            &json!({ "note": "send X-API-Key to authenticate" }),
        )
        .unwrap();
        let mode = std::fs::metadata(&mention).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o644);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn devin_and_windsurf_use_separate_config_files() {
        assert_ne!(ide("devin").config_path, ide("windsurf").config_path);
    }

    #[test]
    fn codex_toml_entry_uses_http_headers() {
        let entry = build_keenable_entry(&ide("codex"), Some("keen_x"));
        assert_eq!(entry["url"], json!(format!("{}/mcp", DEFAULT_API_BASE_URL)));
        // TOML style nests the key under http_headers, not headers.
        assert_eq!(entry["http_headers"]["X-API-Key"], json!("keen_x"));
        assert!(entry.get("headers").is_none());
    }

    #[test]
    fn keyless_codex_entry_uses_the_public_endpoint() {
        let entry = build_keenable_entry(&ide("codex"), None);
        assert_eq!(entry["url"], json!(mcp_public_url()));
        assert!(entry.get("http_headers").is_none());
        assert!(is_keenable_url(entry["url"].as_str().unwrap()));
    }

    #[test]
    fn extract_url_handles_all_styles() {
        assert_eq!(extract_url(&json!({"url": "u"})).as_deref(), Some("u"));
        assert_eq!(
            extract_url(&json!({"serverUrl": "s"})).as_deref(),
            Some("s")
        );
        // Legacy npx mcp-remote: the URL is the second arg.
        assert_eq!(
            extract_url(&json!({"command": "npx", "args": ["mcp-remote", "https://x/mcp"]}))
                .as_deref(),
            Some("https://x/mcp"),
        );
        assert_eq!(extract_url(&json!({"command": "foo"})), None);
    }

    #[test]
    fn keenable_url_matches_prod_and_test() {
        assert!(is_keenable_url("https://api.keenable.ai/mcp"));
        assert!(is_keenable_url("https://api-test.keenable.ai/mcp"));
        assert!(!is_keenable_url("https://example.com/mcp"));
        assert!(!is_keenable_url("https://api.keenable.ai.evil.example/mcp"));
        assert!(!is_keenable_url(
            "https://example.com/mcp?u=api.keenable.ai"
        ));
        assert!(is_keenable_url("https://API.keenable.ai/mcp-public"));
    }

    #[test]
    fn conflicting_name_is_substring_and_case_insensitive() {
        assert!(is_conflicting_name("brave-search"));
        assert!(is_conflicting_name("my-Tavily-server")); // substring, any case
        assert!(!is_conflicting_name("keenable"));
        assert!(!is_conflicting_name("filesystem"));
    }

    #[test]
    fn extract_entry_api_key_from_headers_and_legacy_args() {
        assert_eq!(
            extract_entry_api_key(&json!({"headers": {"X-API-Key": "k1"}})).as_deref(),
            Some("k1"),
        );
        assert_eq!(
            extract_entry_api_key(&json!({"http_headers": {"X-API-Key": "k2"}})).as_deref(),
            Some("k2"),
        );
        assert_eq!(
            extract_entry_api_key(&json!({"args": ["--header", "X-API-Key:k3"]})).as_deref(),
            Some("k3"),
        );
        assert_eq!(extract_entry_api_key(&json!({"url": "u"})), None);
        // Header names are case-insensitive.
        assert_eq!(
            extract_entry_api_key(&json!({"headers": {"x-api-key": "k4"}})).as_deref(),
            Some("k4"),
        );
        assert_eq!(
            extract_entry_api_key(&json!({"args": ["--header", "x-api-key:k5"]})).as_deref(),
            Some("k5"),
        );
    }
}
