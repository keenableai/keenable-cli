//! Retries and the per-attempt timeout of `search` and `fetch`
//! (`--retries`, `--timeout`). `main` installs the policy once; the request
//! path reads it.

use std::sync::OnceLock;
use std::time::Duration;

use crate::api::{ApiError, exit_code};

/// Per-attempt HTTP timeout without `--timeout`, in seconds.
pub const DEFAULT_TIMEOUT_SECS: u64 = 60;
/// Largest `--timeout`: the daemon's drain on a restart is bounded too.
pub const MAX_TIMEOUT_SECS: u64 = 300;
/// Retries after the first attempt without `--retries`.
pub const DEFAULT_RETRIES: u32 = 2;
/// Largest `--retries`.
pub const MAX_RETRIES: u32 = 10;
/// The longest `Retry-After` waited for. A longer wait (an hourly limit) is
/// not retried: the error, with its retry time, is shown at once.
pub const MAX_RETRY_WAIT_SECS: u64 = 30;
/// Backoff between attempts without a `Retry-After`: 1s, 2s, 4s, then 8s.
const BACKOFF_CAP_SECS: u64 = 8;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Policy {
    pub timeout: Duration,
    pub retries: u32,
}

impl Default for Policy {
    fn default() -> Self {
        Policy {
            timeout: Duration::from_secs(DEFAULT_TIMEOUT_SECS),
            retries: DEFAULT_RETRIES,
        }
    }
}

static POLICY: OnceLock<Policy> = OnceLock::new();

/// Record the policy of this run (once, from `main`).
pub fn install(policy: Policy) {
    let _ = POLICY.set(policy);
}

/// The policy of this run: the default when none was installed.
pub fn policy() -> Policy {
    POLICY.get().copied().unwrap_or_default()
}

/// How long to wait before the next attempt after `err` failed attempt
/// number `attempt` (0 for the first), or None when it is not retried:
///
/// - a Keenable 429 (rate limited): after its `Retry-After`, when that is at
///   most `MAX_RETRY_WAIT_SECS`; after the backoff when the API sent none;
/// - a server error (5xx or `api_error`) and a transport error that is not a
///   timeout: after the backoff. Not when `billed`: a keyed fetch bills every
///   page, and the failure may come after the API billed them. A timeout is
///   not retried either: it would multiply an already long wait (lower
///   `--timeout` to fail sooner).
///
/// Everything else (a bad request, a rejected key, out of credits, a target
/// page's failure, a local error) fails the same way every time.
pub fn wait_before_retry(err: &ApiError, attempt: u32, billed: bool) -> Option<Duration> {
    let code = err.exit_code();
    if code == exit_code::RATE_LIMITED && err.status == 429 {
        return match err.retry_after {
            Some(secs) if secs > MAX_RETRY_WAIT_SECS => None,
            Some(secs) => Some(Duration::from_secs(secs.max(1))),
            None => Some(backoff(attempt)),
        };
    }
    if billed {
        return None;
    }
    let server = code == exit_code::SERVER;
    let transport = err.status == 0 && err.transport && !err.timeout && !fails_every_time(err);
    (server || transport).then(|| backoff(attempt))
}

/// A transport failure that a retry can't fix: a refused redirect or an
/// untrusted certificate. Read from the error chain, which the daemon
/// forwards too.
fn fails_every_time(err: &ApiError) -> bool {
    err.chain.iter().any(|link| {
        let link = link.to_ascii_lowercase();
        // The certificate words are the ones `net::transport_hint` reads.
        [
            "refused a redirect",
            "certificate",
            "unknownissuer",
            "unknown issuer",
            "self-signed",
            "self signed",
        ]
        .iter()
        .any(|needle| link.contains(needle))
    })
}

/// 2^attempt seconds, capped, plus up to 250ms of jitter so parallel runs
/// don't retry in step.
fn backoff(attempt: u32) -> Duration {
    let secs = 1u64
        .checked_shl(attempt)
        .unwrap_or(BACKOFF_CAP_SECS)
        .min(BACKOFF_CAP_SECS);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    Duration::from_secs(secs) + Duration::from_millis(u64::from(nanos % 250))
}

/// The stderr line before a retry: what failed, and when the next attempt
/// goes out.
pub fn retry_notice(err: &ApiError, wait: Duration, retry: u32, of: u32) -> String {
    let shown = err.display();
    let what = match err.status {
        0 => shown,
        status if shown.contains(&format!("HTTP {status}")) => shown,
        status => format!("{shown} (HTTP {status})"),
    };
    format!(
        "{}; retrying in {}s (retry {retry} of {of})",
        what.trim_end_matches('.'),
        wait.as_secs().max(1)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(status: u16) -> ApiError {
        ApiError {
            status,
            error: "x".into(),
            ..Default::default()
        }
    }

    fn secs(wait: Option<Duration>) -> Option<u64> {
        wait.map(|d| d.as_secs())
    }

    #[test]
    fn a_429_waits_for_its_retry_after_up_to_the_cap() {
        let mut e = status(429);
        e.retry_after = Some(3);
        assert_eq!(secs(wait_before_retry(&e, 0, false)), Some(3));
        // Billing doesn't matter: a rate-limited call did nothing.
        assert_eq!(secs(wait_before_retry(&e, 0, true)), Some(3));
        e.retry_after = Some(0);
        assert_eq!(secs(wait_before_retry(&e, 0, false)), Some(1));
        e.retry_after = Some(MAX_RETRY_WAIT_SECS + 1);
        assert_eq!(wait_before_retry(&e, 0, false), None);
        e.retry_after = None;
        assert_eq!(secs(wait_before_retry(&e, 1, false)), Some(2));
    }

    #[test]
    fn a_target_429_is_not_retried() {
        let mut e = status(429);
        e.error_type = Some("target_error".into());
        assert_eq!(wait_before_retry(&e, 0, false), None);
    }

    #[test]
    fn server_and_transport_errors_back_off_unless_billed() {
        for (i, e) in [
            status(500),
            status(503),
            ApiError {
                transport: true,
                ..Default::default()
            },
            ApiError {
                status: 400,
                error_type: Some("api_error".into()),
                ..Default::default()
            },
        ]
        .iter()
        .enumerate()
        {
            assert_eq!(secs(wait_before_retry(e, 0, false)), Some(1), "case {i}");
            assert_eq!(secs(wait_before_retry(e, 2, false)), Some(4), "case {i}");
            assert_eq!(secs(wait_before_retry(e, 30, false)), Some(8), "case {i}");
            assert_eq!(wait_before_retry(e, 0, true), None, "case {i}");
        }
    }

    #[test]
    fn a_refused_redirect_or_untrusted_certificate_is_not_retried() {
        for link in [
            "refused a redirect to another origin (https://x.example)",
            "invalid peer certificate: UnknownIssuer",
        ] {
            let e = ApiError {
                transport: true,
                chain: vec!["error sending request".into(), link.into()],
                ..Default::default()
            };
            assert_eq!(wait_before_retry(&e, 0, false), None, "{link}");
        }
    }

    #[test]
    fn timeouts_and_client_errors_are_not_retried() {
        let timeout = ApiError {
            transport: true,
            timeout: true,
            ..Default::default()
        };
        assert_eq!(wait_before_retry(&timeout, 0, false), None);
        for code in [400, 401, 402, 403, 404, 422] {
            assert_eq!(wait_before_retry(&status(code), 0, false), None, "{code}");
        }
        // A local error (no HTTP answer, not a transport failure).
        assert_eq!(wait_before_retry(&ApiError::default(), 0, false), None);
    }

    #[test]
    fn the_notice_names_the_status_and_the_wait() {
        let mut e = status(503);
        e.error = "Request failed (HTTP 503 Service Unavailable)".into();
        assert_eq!(
            retry_notice(&e, Duration::from_millis(2100), 1, 2),
            "Request failed (HTTP 503 Service Unavailable); retrying in 2s (retry 1 of 2)"
        );
        e.error = "Service Unavailable".into();
        assert_eq!(
            retry_notice(&e, Duration::from_secs(1), 1, 2),
            "Service Unavailable (HTTP 503); retrying in 1s (retry 1 of 2)"
        );
        let t = ApiError {
            error: "Network error".into(),
            transport: true,
            ..Default::default()
        };
        assert_eq!(
            retry_notice(&t, Duration::from_secs(1), 2, 2),
            "Network error; retrying in 1s (retry 2 of 2)"
        );
    }
}
