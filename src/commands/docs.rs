//! `keenable docs [TOPIC] [CODE]`: open (or print) the docs page for a topic.
//! No API call, no config: the table below is the whole command.

use std::io::IsTerminal;

use crate::constants::DOCS_BASE_URL;
use crate::ui;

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
    /// keenable setup skills: agent skills for coding agents
    #[value(alias = "setup")]
    Skills,
    /// keenable search
    Search,
    /// keenable fetch
    Fetch,
    /// keenable monitors
    Monitors,
    /// keenable feedback: tell Keenable what helped
    Feedback,
    /// keenable config (default and forced search mode)
    Config,
    /// keenable status: the account, key and balance in use
    Status,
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
            Topic::Skills => "/cli#agent-skills",
            Topic::Search => "/cli#search",
            Topic::Fetch => "/cli#fetch",
            Topic::Monitors => "/cli#monitors",
            Topic::Feedback => "/api-reference/feedback",
            Topic::Config => "/cli#search-mode",
            Topic::Status => "/cli#check-your-login",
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
    "attachment_too_large",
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
    "contact_delivery_failed",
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
    "feedback_contains_secret",
    "feedback_target_not_found",
    "feedback_unavailable",
    "feedback_zdr_unsupported",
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
    "invalid_upload",
    "keyless_monthly_budget_exhausted",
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
    "too_many_attachments",
    "unauthenticated",
    "unknown_parameter",
    "unknown_tool",
    "unprocessable",
    "unsupported_content_encoding",
    "unsupported_grant_type",
    "user_code_not_found",
    "user_code_used",
    "version_not_found",
    "zdr_get_unsupported",
    "zdr_header_not_enabled",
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
/// read as `_` (so the anchor spelling works too). `None` unless it has the
/// shape every catalog code has: a letter first, then letters and digits in
/// parts joined by single underscores (`invalid_api_key`). So `___`, `9` or
/// `_x_` never become an anchor such as `#---`.
fn normalize_code(raw: &str) -> Option<String> {
    let code = raw.trim().to_ascii_lowercase().replace('-', "_");
    let alnum = |part: &str| {
        !part.is_empty()
            && part
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    };
    let well_formed =
        code.starts_with(|c: char| c.is_ascii_lowercase()) && code.split('_').all(alnum);
    well_formed.then_some(code)
}

/// The URL for a topic and an optional error code. `Err` is a usage error
/// (exit 2): a code after any topic but `errors`, or a malformed code.
pub fn resolve(topic: Option<Topic>, code: Option<&str>) -> Result<Target, String> {
    let topic = topic.unwrap_or(Topic::Cli);
    let url = format!("{DOCS_BASE_URL}{}", topic.path());
    let Some(raw) = code else {
        return Ok(Target {
            url,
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
            "\"{}\" is not an error code (codes start with a letter and join letters and digits with single underscores, e.g. invalid_api_key)",
            ui::one_line(raw)
        ));
    };
    // The errors page anchor, the same as the catalog's `docs_anchor`:
    // `invalid_api_key` -> `invalid-api-key`.
    Ok(Target {
        url: format!("{url}#{}", code.replace('_', "-")),
        unknown_code: ERROR_CODES
            .binary_search(&code.as_str())
            .is_err()
            .then_some(code),
    })
}

pub fn docs(target: Target, print: bool) {
    // Open the page in a browser only for a person at a terminal: piped
    // stdout or `--print` gets the bare URL, so scripts can use it.
    let open_browser = !print && std::io::stdout().is_terminal();
    if let Some(url) = open_or_print(&target, open_browser, |url| open::that(url)) {
        ui::stdout(&format!("{url}\n"));
    }
}

/// Opens the page with `opener` when `open_browser`, reporting on stderr.
/// Returns the URL when it belongs on stdout: not opening, or opening failed.
fn open_or_print(
    target: &Target,
    open_browser: bool,
    opener: impl FnOnce(&str) -> std::io::Result<()>,
) -> Option<&str> {
    let unknown_code_msg = target.unknown_code.as_ref().map(|code| {
        format!(
            "\"{code}\" is not an error code this CLI knows; the page may have no section for it"
        )
    });
    if !open_browser {
        if let Some(msg) = &unknown_code_msg {
            ui::warning_line(msg);
        }
        return Some(&target.url);
    }
    ui::header("keenable docs");
    if let Some(msg) = &unknown_code_msg {
        ui::warning(msg);
    }
    match opener(&target.url) {
        Ok(()) => {
            ui::success(&format!("Opened {}", target.url));
            None
        }
        Err(e) => {
            ui::warning("Could not open a browser. Open this link:");
            if crate::net::verbose() {
                ui::info(&format!("Cause: {}", ui::one_line(&e.to_string())));
            }
            Some(&target.url)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::tests::catalog;
    use clap::ValueEnum;

    fn url(topic: Option<Topic>, code: Option<&str>) -> String {
        resolve(topic, code).expect("resolves").url
    }

    #[test]
    fn open_or_print_opens_the_url_or_hands_it_back() {
        let target = resolve(Some(Topic::Fetch), None).unwrap();
        let mut opened = None;
        let printed = open_or_print(&target, true, |url| {
            opened = Some(url.to_string());
            Ok(())
        });
        assert_eq!(
            opened.as_deref(),
            Some("https://docs.keenable.ai/cli#fetch")
        );
        assert_eq!(printed, None, "an opened page prints nothing on stdout");

        let printed = open_or_print(&target, true, |_| Err(std::io::Error::other("no browser")));
        assert_eq!(
            printed,
            Some(target.url.as_str()),
            "a failed open falls back to the URL"
        );

        let printed = open_or_print(&target, false, |_| panic!("must not open"));
        assert_eq!(printed, Some(target.url.as_str()));
    }

    #[test]
    fn the_default_topic_is_the_cli_reference() {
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
        for bad in [
            "",
            "  ",
            "a b",
            "x#y",
            "../cli",
            "ünïcode",
            "___",
            "-",
            "9",
            "9lives",
            "_x",
            "x_",
            "a__b",
            "a--b",
        ] {
            assert!(resolve(Some(Topic::Errors), Some(bad)).is_err(), "{bad:?}");
        }
        assert!(resolve(Some(Topic::Search), Some("invalid_api_key")).is_err());
        assert!(resolve(None, Some("invalid_api_key")).is_err());
    }

    #[test]
    fn every_catalog_code_has_the_accepted_shape() {
        for code in ERROR_CODES {
            assert_eq!(normalize_code(code).as_deref(), Some(*code));
        }
        // The anchor spelling and any case still work.
        assert_eq!(
            normalize_code(" Invalid-API-Key ").as_deref(),
            Some("invalid_api_key")
        );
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
