//! `keenable docs [TOPIC] [CODE]`: open (or print) the docs page for a topic.
//! No API call, no config: the table below is the whole command.

use std::io::IsTerminal;

use crate::ui;

/// The public docs site. Every URL `keenable docs` gives starts with it.
pub const DOCS_BASE_URL: &str = "https://docs.keenable.ai";

/// A docs topic. clap matches the name or an alias, ignoring case; the
/// kebab-case variant name is the topic's name (`ExitCodes` is `exit-codes`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Topic {
    /// The CLI reference (the default)
    Cli,
    /// Install the CLI
    Install,
    /// keenable login / logout and API keys
    #[value(alias = "auth", alias = "logout")]
    Login,
    /// keenable configure-mcp / reset
    #[value(alias = "configure-mcp", alias = "reset")]
    Mcp,
    /// keenable search
    Search,
    /// keenable fetch
    Fetch,
    /// keenable monitors
    Monitors,
    /// keenable config (default and forced search mode)
    Config,
    /// --session-id
    #[value(alias = "session-id")]
    Session,
    /// API errors; add an error code for its section
    Errors,
    /// Exit codes of search, fetch and monitors
    ExitCodes,
    /// keenable update
    Update,
    /// Proxies, CA certificates and -v
    #[value(alias = "network")]
    Proxy,
    /// KEENABLE_API_URL
    ApiUrl,
    /// The HTTP API reference
    Api,
    /// Rate limits with and without a key
    RateLimits,
}

impl Topic {
    /// The page (and Mintlify heading anchor) on the docs site. Anchors are
    /// the heading text lowercased, spaces as `-`, punctuation dropped.
    pub fn path(self) -> &'static str {
        match self {
            Topic::Cli => "/cli",
            Topic::Install => "/cli#installation",
            Topic::Login => "/cli#authentication",
            Topic::Mcp => "/cli#mcp-setup",
            Topic::Search => "/cli#search",
            Topic::Fetch => "/cli#fetch",
            Topic::Monitors => "/cli#monitors",
            Topic::Config => "/cli#search-mode",
            Topic::Session => "/cli#session-ids",
            Topic::Errors => "/errors",
            Topic::ExitCodes => "/cli#exit-codes",
            Topic::Update => "/cli#updating",
            Topic::Proxy => "/cli#proxies-and-corporate-networks",
            Topic::ApiUrl => "/cli#api-base-url",
            Topic::Api => "/api-reference",
            Topic::RateLimits => "/rate-limits",
        }
    }
}

/// Every error code in the backend's catalog, sorted. A copy of the codes in
/// `tests/fixtures/error-catalog.json` (`catalog_codes_match_the_fixture`
/// fails until this list matches it): 3 KB in the binary instead of the 70 KB
/// catalog, and no runtime JSON parse.
const ERROR_CODES: &[&str] = &[
    "admin_required",
    "allowance_unavailable",
    "api_key_required",
    "auth_internal_error",
    "auth_unavailable",
    "authorization_pending",
    "balance_check_unavailable",
    "billing_account_not_found",
    "card_expired",
    "card_not_found",
    "card_storage_unavailable",
    "card_too_large",
    "company_email_required",
    "content_not_extracted",
    "credentials_forbidden",
    "device_code_already_used",
    "device_code_client_mismatch",
    "device_code_denied",
    "device_code_expired",
    "device_login_unavailable",
    "dns_lookup_failed",
    "domain_record_missing",
    "domain_taken",
    "endpoint_moved",
    "fetch_mode_unavailable",
    "fetch_rate_limited",
    "fetcher_unavailable",
    "forbidden",
    "idempotency_conflict",
    "insufficient_credits",
    "internal_error",
    "internal_route_not_public",
    "invalid_api_key",
    "invalid_authorization_header",
    "invalid_bearer_token",
    "invalid_json",
    "invalid_or_expired_promo_code",
    "invalid_parameter",
    "invalid_request",
    "invalid_session_token",
    "last_admin",
    "mcp_host_not_allowed",
    "mcp_message_too_complex",
    "mcp_not_acceptable",
    "mcp_origin_not_allowed",
    "member_roles_not_enabled",
    "method_not_allowed",
    "missing_api_key",
    "missing_app_title",
    "missing_parameter",
    "missing_session_token",
    "mode_requires_api_key",
    "monitor_limit_reached",
    "monitor_option_not_supported",
    "monitors_not_enabled",
    "monitors_unavailable",
    "no_active_organization",
    "not_found",
    "not_stored",
    "page_not_found",
    "paid_rate_limit_per_second",
    "payment_facilitator_error",
    "payment_rejected",
    "payment_required",
    "payment_settlement_failed",
    "payment_verification_unavailable",
    "payments_region_unavailable",
    "payments_unavailable",
    "private_url_not_allowed",
    "promo_card_required",
    "promo_card_reused",
    "promo_code_not_active",
    "promo_new_accounts_only",
    "public_domain_requires_api_key",
    "public_rate_limit_domain",
    "public_rate_limit_hourly",
    "public_rate_limit_per_second",
    "query_rejected",
    "rate_limit_per_second",
    "rate_limited",
    "remove_self",
    "request_rejected",
    "request_too_large",
    "route_not_found",
    "run_in_progress",
    "search_failed_upstream",
    "search_overloaded",
    "search_rate_limited",
    "search_rejected_upstream",
    "search_upstream_error",
    "select_concurrency_limited",
    "select_disabled",
    "select_internal_error",
    "select_query_failed",
    "select_query_invalid",
    "select_timeout",
    "select_unavailable",
    "service_not_configured",
    "sign_in_required",
    "slow_down",
    "target_blocked",
    "target_http_error",
    "target_paywalled",
    "target_rate_limited",
    "target_timeout",
    "target_unreachable",
    "target_wrong_page",
    "time_machine_not_enabled",
    "time_machine_versions_unavailable",
    "unauthenticated",
    "unknown_parameter",
    "unknown_tool",
    "unprocessable",
    "unsupported_content_encoding",
    "unsupported_grant_type",
    "user_code_not_found",
    "user_code_used",
    "version_not_found",
    "zdr_prompt_unsupported",
    "zdr_unsupported_profile",
    "zeroclick_allowance_denied",
    "zeroclick_request_id_missing",
    "zeroclick_signature_expired",
    "zeroclick_signature_invalid",
    "zeroclick_signature_malformed",
    "zeroclick_signature_missing",
    "zeroclick_signing_key_unknown",
];

/// What `keenable docs` resolved to.
#[derive(Debug, PartialEq, Eq)]
pub struct Target {
    pub url: String,
    /// An error code that is well formed but not in `ERROR_CODES`: the URL
    /// still follows the pattern (a newer API may send codes this CLI
    /// predates), with a warning.
    pub unknown_code: Option<String>,
}

/// An error code as typed, normalized for lookup: trimmed, lowercased, `-`
/// read as `_` (so the anchor spelling works too). `None` when it is empty or
/// has any other character, which no code has and no URL anchor should.
pub fn normalize_code(raw: &str) -> Option<String> {
    let code = raw.trim().to_ascii_lowercase().replace('-', "_");
    let well_formed = !code.is_empty()
        && code
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    well_formed.then_some(code)
}

/// The errors page anchor for a code: `invalid_api_key` -> `invalid-api-key`,
/// the same as the catalog's `docs_anchor`.
pub fn error_anchor(code: &str) -> String {
    code.replace('_', "-")
}

pub fn is_known_code(code: &str) -> bool {
    ERROR_CODES.binary_search(&code).is_ok()
}

/// The URL for a topic and an optional error code. `Err` is a usage error
/// (exit 2): a code after any topic but `errors`, or a malformed code.
pub fn resolve(topic: Option<Topic>, code: Option<&str>) -> Result<Target, String> {
    let topic = topic.unwrap_or(Topic::Cli);
    let Some(raw) = code else {
        return Ok(Target {
            url: format!("{DOCS_BASE_URL}{}", topic.path()),
            unknown_code: None,
        });
    };
    if topic != Topic::Errors {
        return Err(format!(
            "an error code goes only after the `errors` topic, e.g. `keenable docs errors {}`",
            ui::one_line(raw)
        ));
    }
    let Some(code) = normalize_code(raw) else {
        return Err(format!(
            "\"{}\" is not an error code (codes are letters, digits and underscores, e.g. invalid_api_key)",
            ui::one_line(raw)
        ));
    };
    Ok(Target {
        url: format!("{DOCS_BASE_URL}/errors#{}", error_anchor(&code)),
        unknown_code: (!is_known_code(&code)).then_some(code),
    })
}

/// Open the page in a browser only for a person at a terminal: piped stdout
/// or `--print` gets the bare URL, so scripts can use it.
pub fn should_open(print: bool, stdout_is_terminal: bool) -> bool {
    !print && stdout_is_terminal
}

pub fn docs(target: Target, print: bool) {
    let open = should_open(print, std::io::stdout().is_terminal());
    if open {
        ui::header("keenable docs");
    }
    if let Some(code) = &target.unknown_code {
        let msg = format!(
            "\"{code}\" is not an error code this CLI knows; the page may have no section for it"
        );
        if open {
            ui::warning(&msg);
        } else {
            ui::warning_line(&msg);
        }
    }
    if !open {
        ui::stdout(&format!("{}\n", target.url));
        return;
    }
    match open::that(&target.url) {
        Ok(()) => ui::success(&format!("Opened {}", target.url)),
        Err(e) => {
            ui::warning("Could not open a browser. Open this link:");
            if crate::net::verbose() {
                ui::info(&format!("Cause: {}", ui::one_line(&e.to_string())));
            }
            ui::stdout(&format!("{}\n", target.url));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::ValueEnum;

    fn url(topic: Option<Topic>, code: Option<&str>) -> String {
        resolve(topic, code).expect("resolves").url
    }

    #[test]
    fn every_topic_has_its_url() {
        let expected: &[(Topic, &str)] = &[
            (Topic::Cli, "https://docs.keenable.ai/cli"),
            (Topic::Install, "https://docs.keenable.ai/cli#installation"),
            (Topic::Login, "https://docs.keenable.ai/cli#authentication"),
            (Topic::Mcp, "https://docs.keenable.ai/cli#mcp-setup"),
            (Topic::Search, "https://docs.keenable.ai/cli#search"),
            (Topic::Fetch, "https://docs.keenable.ai/cli#fetch"),
            (Topic::Monitors, "https://docs.keenable.ai/cli#monitors"),
            (Topic::Config, "https://docs.keenable.ai/cli#search-mode"),
            (Topic::Session, "https://docs.keenable.ai/cli#session-ids"),
            (Topic::Errors, "https://docs.keenable.ai/errors"),
            (Topic::ExitCodes, "https://docs.keenable.ai/cli#exit-codes"),
            (Topic::Update, "https://docs.keenable.ai/cli#updating"),
            (
                Topic::Proxy,
                "https://docs.keenable.ai/cli#proxies-and-corporate-networks",
            ),
            (Topic::ApiUrl, "https://docs.keenable.ai/cli#api-base-url"),
            (Topic::Api, "https://docs.keenable.ai/api-reference"),
            (Topic::RateLimits, "https://docs.keenable.ai/rate-limits"),
        ];
        assert_eq!(
            expected.len(),
            Topic::value_variants().len(),
            "a topic is missing here"
        );
        for (topic, want) in expected {
            assert_eq!(url(Some(*topic), None), *want, "{topic:?}");
        }
        assert_eq!(url(None, None), "https://docs.keenable.ai/cli");
    }

    #[test]
    fn topic_names_and_aliases_ignore_case() {
        for (name, topic) in [
            ("exit-codes", Topic::ExitCodes),
            ("API-URL", Topic::ApiUrl),
            ("rate-limits", Topic::RateLimits),
            ("Auth", Topic::Login),
            ("logout", Topic::Login),
            ("configure-mcp", Topic::Mcp),
            ("RESET", Topic::Mcp),
            ("session-id", Topic::Session),
            ("network", Topic::Proxy),
        ] {
            assert_eq!(Topic::from_str(name, true), Ok(topic), "{name}");
        }
        assert!(Topic::from_str("nope", true).is_err());
    }

    #[test]
    fn error_codes_map_to_the_catalog_anchor() {
        for (code, want) in [
            (
                "invalid_api_key",
                "https://docs.keenable.ai/errors#invalid-api-key",
            ),
            (
                "INVALID_API_KEY",
                "https://docs.keenable.ai/errors#invalid-api-key",
            ),
            (
                "invalid-api-key",
                "https://docs.keenable.ai/errors#invalid-api-key",
            ),
            (
                " rate_limited ",
                "https://docs.keenable.ai/errors#rate-limited",
            ),
        ] {
            let target = resolve(Some(Topic::Errors), Some(code)).unwrap();
            assert_eq!(target.url, want, "{code:?}");
            assert_eq!(target.unknown_code, None, "{code:?}");
        }
    }

    #[test]
    fn every_catalog_code_links_to_its_docs_url() {
        for entry in catalog() {
            let code = entry["code"].as_str().unwrap();
            let target = resolve(Some(Topic::Errors), Some(code)).unwrap();
            assert_eq!(target.url, entry["docs_url"].as_str().unwrap(), "{code}");
            assert_eq!(target.unknown_code, None, "{code}");
        }
    }

    #[test]
    fn an_unknown_code_keeps_the_pattern_and_is_flagged() {
        let target = resolve(Some(Topic::Errors), Some("Brand_New_Code")).unwrap();
        assert_eq!(target.url, "https://docs.keenable.ai/errors#brand-new-code");
        assert_eq!(target.unknown_code.as_deref(), Some("brand_new_code"));
    }

    #[test]
    fn a_malformed_code_or_a_code_after_another_topic_is_a_usage_error() {
        for bad in ["", "  ", "a b", "x#y", "../cli", "ünïcode"] {
            assert!(resolve(Some(Topic::Errors), Some(bad)).is_err(), "{bad:?}");
        }
        assert!(resolve(Some(Topic::Search), Some("invalid_api_key")).is_err());
        assert!(resolve(None, Some("invalid_api_key")).is_err());
    }

    #[test]
    fn opens_only_at_a_terminal_without_print() {
        assert!(should_open(false, true));
        assert!(!should_open(true, true));
        assert!(!should_open(false, false));
        assert!(!should_open(true, false));
    }

    fn catalog() -> Vec<serde_json::Value> {
        serde_json::from_str(include_str!("../../tests/fixtures/error-catalog.json")).unwrap()
    }

    #[test]
    fn catalog_codes_match_the_fixture() {
        let mut codes: Vec<String> = catalog()
            .iter()
            .map(|e| e["code"].as_str().unwrap().to_string())
            .collect();
        codes.sort();
        assert_eq!(
            ERROR_CODES, codes,
            "ERROR_CODES must list the catalog's codes, sorted (binary search relies on it)"
        );
    }
}
