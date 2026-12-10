//! `--retries` and `--timeout` for search and fetch: which failures
//! are retried, how long to wait before the next attempt, and the per-attempt
//! timeout every API client and the daemon use.
//!
//! Retried: a transport failure (timeouts included), 408, 429 and any 5xx,
//! and any error whose body says `retryable: true`. Never retried: an error
//! whose body says `retryable: false`, a 429 that only a key fixes
//! (`public_domain_requires_api_key`), and a wait longer than
//! `MAX_RETRY_WAIT` (a keyless hourly limit): those fail at once with the
//! time to wait. Monitors calls don't use this: one attempt each.

use std::sync::OnceLock;
use std::time::Duration;

use crate::api::ApiError;

/// Retries after the first attempt, when `--retries` is not given.
pub const DEFAULT_RETRIES: u32 = 2;
/// Seconds each attempt may take, when `--timeout` is not given.
pub const DEFAULT_TIMEOUT_SECS: u64 = 30;
/// The longest wait before a retry. A server that asks for more (a keyless
/// hourly limit) is not retried: the error says when to try again.
pub const MAX_RETRY_WAIT: Duration = Duration::from_secs(60);
/// The first backoff wait, doubled for each retry up to `MAX_BACKOFF`.
const FIRST_BACKOFF: Duration = Duration::from_millis(500);
const MAX_BACKOFF: Duration = Duration::from_secs(8);

static RETRIES: OnceLock<u32> = OnceLock::new();
static TIMEOUT: OnceLock<Duration> = OnceLock::new();

/// Record `--retries` / `--timeout` once per run (`main`). Unset flags keep
/// the defaults.
pub fn install(retries: Option<u32>, timeout_secs: Option<u64>) {
    if let Some(n) = retries {
        let _ = RETRIES.set(n);
    }
    if let Some(s) = timeout_secs {
        let _ = TIMEOUT.set(Duration::from_secs(s));
    }
}

/// Retries after the first attempt.
pub fn retries() -> u32 {
    RETRIES.get().copied().unwrap_or(DEFAULT_RETRIES)
}

/// How long one attempt may take, response body included.
pub fn timeout() -> Duration {
    TIMEOUT
        .get()
        .copied()
        .unwrap_or(Duration::from_secs(DEFAULT_TIMEOUT_SECS))
}

/// Whether `err` is worth another attempt, whatever the wait.
fn retryable(err: &ApiError) -> bool {
    if let Some(flag) = err.retryable {
        return flag;
    }
    if err.code.as_deref() == Some("public_domain_requires_api_key") {
        return false;
    }
    match err.status {
        0 => err.transport,
        408 | 429 => true,
        500..=599 => true,
        _ => false,
    }
}

/// The wait before retry number `retry` (0 for the first retry) after
/// `err`, or None when it is not retried: not retryable, or the server asks
/// for a wait over `MAX_RETRY_WAIT`. The server's `Retry-After` (else
/// `X-RateLimit-Reset`) wins over the backoff.
pub fn wait_before_retry(err: &ApiError, retry: u32) -> Option<Duration> {
    if !retryable(err) {
        return None;
    }
    let asked = err.retry_after.map(Duration::from_secs).or_else(|| {
        err.rate_limit_reset
            .as_deref()
            .and_then(seconds_until)
            .map(Duration::from_secs)
    });
    match asked {
        Some(wait) if wait > MAX_RETRY_WAIT => None,
        Some(wait) => Some(wait),
        None => Some(backoff(retry)),
    }
}

/// 0.5s, 1s, 2s, 4s, 8s, 8s, ... plus up to a quarter more, so parallel
/// callers that failed together don't retry together.
fn backoff(retry: u32) -> Duration {
    let base = FIRST_BACKOFF
        .saturating_mul(1u32.checked_shl(retry).unwrap_or(u32::MAX))
        .min(MAX_BACKOFF);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    base + base.mul_f64(f64::from(nanos % 1000) / 4000.0)
}

/// Seconds from now until an `X-RateLimit-Reset` time
/// (`YYYY-MM-DDTHH:MM:SS[.fff]Z`), rounded up; 0 when it has passed. None
/// for any other form.
fn seconds_until(reset: &str) -> Option<u64> {
    let at = parse_utc(reset)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs_f64();
    Some((at - now).max(0.0).ceil() as u64)
}

/// A `Retry-After` header in seconds: delay-seconds, or an HTTP date
/// (`Sun, 06 Nov 1994 08:49:37 GMT`) counted from now (0 once passed).
/// None for anything else.
pub fn retry_after_seconds(value: &str) -> Option<u64> {
    let value = value.trim();
    if let Ok(secs) = value.parse::<u64>() {
        return Some(secs);
    }
    let at = parse_http_date(value)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs_f64();
    Some((at - now).max(0.0).ceil() as u64)
}

/// Unix seconds of an IMF-fixdate (`Sun, 06 Nov 1994 08:49:37 GMT`), the
/// HTTP date form servers send.
fn parse_http_date(text: &str) -> Option<f64> {
    let rest = text.split_once(", ")?.1.strip_suffix(" GMT")?;
    let mut parts = rest.split(' ');
    let day: i64 = parts.next()?.parse().ok()?;
    let month = parts.next()?;
    let y: i64 = parts.next()?.parse().ok()?;
    let time = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let m = MONTHS.iter().position(|&n| n == month)? as i64 + 1;
    let mut t = time.splitn(3, ':').map(|p| p.parse::<i64>().ok());
    let (h, min, sec) = (t.next()??, t.next()??, t.next()??);
    unix_seconds(y, m, day, h, min, sec as f64)
}

/// Unix seconds of a UTC `YYYY-MM-DDTHH:MM:SS[.fff]Z` time.
fn parse_utc(text: &str) -> Option<f64> {
    let text = text.trim().strip_suffix('Z')?;
    let (date, time) = text.split_once('T')?;
    let mut d = date.splitn(3, '-').map(|p| p.parse::<i64>().ok());
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    let mut t = time.splitn(3, ':');
    let h: i64 = t.next()?.parse().ok()?;
    let min: i64 = t.next()?.parse().ok()?;
    let sec: f64 = t.next()?.parse().ok()?;
    unix_seconds(y, m, day, h, min, sec)
}

/// Unix seconds of a UTC civil time, None when a field is out of range
/// (years 1970 to 9999, so the arithmetic can't overflow).
fn unix_seconds(y: i64, m: i64, day: i64, h: i64, min: i64, sec: f64) -> Option<f64> {
    if !(1970..=9999).contains(&y)
        || !(1..=12).contains(&m)
        || !(1..=31).contains(&day)
        || !(0..=23).contains(&h)
        || !(0..=59).contains(&min)
        || !(0.0..61.0).contains(&sec)
    {
        return None;
    }
    // Days from the civil date (Howard Hinnant's days_from_civil).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some((days * 86_400 + h * 3_600 + min * 60) as f64 + sec)
}

/// What a failed attempt was, for the `retrying` notice: `HTTP 503`,
/// `timeout`, or `network error`.
pub fn failure_label(err: &ApiError) -> String {
    match err.status {
        0 if err.timeout => "timeout".into(),
        0 => "network error".into(),
        s => format!("HTTP {s}"),
    }
}

/// `0.5s`, `2s`, `1m 5s`: the wait in a `retrying` notice.
pub fn wait_label(wait: Duration) -> String {
    let ms = wait.as_millis();
    if ms < 10_000 {
        let tenths = (ms + 50) / 100;
        if tenths.is_multiple_of(10) {
            format!("{}s", tenths / 10)
        } else {
            format!("{}.{}s", tenths / 10, tenths % 10)
        }
    } else {
        crate::api::human_wait(wait.as_secs().max(1))
    }
}

/// Run `attempt` up to `1 + retries` times while it fails with a retryable
/// error, sleeping `wait_before_retry` between attempts and calling
/// `notice(err, wait, next_attempt, total)` before each sleep. The final
/// error carries `attempts` (how many were sent).
pub async fn run<T, E, F, Fut>(
    retries: u32,
    mut attempt: F,
    error_of: impl Fn(&mut E) -> &mut ApiError,
    mut notice: impl FnMut(&ApiError, Duration, u32, u32),
) -> Result<T, E>
where
    F: FnMut(u32) -> Fut,
    Fut: std::future::Future<Output = Result<T, E>>,
{
    let total = retries.saturating_add(1);
    let mut n = 0;
    loop {
        n += 1;
        match attempt(n).await {
            Ok(v) => return Ok(v),
            Err(mut e) => {
                let err = error_of(&mut e);
                let wait = (n < total).then(|| wait_before_retry(err, n - 1)).flatten();
                match wait {
                    Some(wait) => {
                        notice(err, wait, n + 1, total);
                        tokio::time::sleep(wait).await;
                    }
                    None => {
                        err.attempts = n;
                        return Err(e);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn err(status: u16) -> ApiError {
        ApiError {
            status,
            error: "x".into(),
            ..Default::default()
        }
    }

    #[test]
    fn transport_408_429_and_5xx_are_retried_other_4xx_are_not() {
        let transport = ApiError {
            transport: true,
            ..Default::default()
        };
        assert!(wait_before_retry(&transport, 0).is_some());
        let timeout = ApiError {
            transport: true,
            timeout: true,
            ..Default::default()
        };
        assert!(wait_before_retry(&timeout, 0).is_some());
        for s in [408, 429, 500, 502, 503, 504] {
            assert!(wait_before_retry(&err(s), 0).is_some(), "{s}");
        }
        for s in [400, 401, 402, 403, 404, 410, 422] {
            assert!(wait_before_retry(&err(s), 0).is_none(), "{s}");
        }
        // A local setup error (no status, not transport) is not retried.
        assert!(wait_before_retry(&ApiError::default(), 0).is_none());
    }

    #[test]
    fn the_bodys_retryable_flag_wins() {
        let mut e = err(500);
        e.retryable = Some(false);
        assert!(wait_before_retry(&e, 0).is_none());
        let mut e = err(409);
        e.retryable = Some(true);
        assert!(wait_before_retry(&e, 0).is_some());
    }

    #[test]
    fn a_429_only_a_key_fixes_is_not_retried() {
        let mut e = err(429);
        e.code = Some("public_domain_requires_api_key".into());
        assert!(wait_before_retry(&e, 0).is_none());
    }

    #[test]
    fn retry_after_wins_and_a_long_wait_is_not_retried() {
        let mut e = err(429);
        e.retry_after = Some(3);
        assert_eq!(wait_before_retry(&e, 0), Some(Duration::from_secs(3)));
        e.retry_after = Some(60);
        assert_eq!(wait_before_retry(&e, 0), Some(Duration::from_secs(60)));
        e.retry_after = Some(61);
        assert_eq!(wait_before_retry(&e, 0), None);
    }

    #[test]
    fn a_reset_time_is_the_wait_when_there_is_no_retry_after() {
        let mut e = err(429);
        e.rate_limit_reset = Some("2000-01-01T00:00:00.000Z".into());
        // Already passed: retry at once.
        assert_eq!(wait_before_retry(&e, 0), Some(Duration::ZERO));
        e.rate_limit_reset = Some("2999-01-01T00:00:00Z".into());
        assert_eq!(wait_before_retry(&e, 0), None);
        // A form it can't read falls back to the backoff.
        e.rate_limit_reset = Some("soon".into());
        assert!(wait_before_retry(&e, 0).is_some());
    }

    #[test]
    fn parse_utc_reads_the_reset_format() {
        assert_eq!(parse_utc("1970-01-01T00:00:00Z"), Some(0.0));
        let t = parse_utc("2026-11-02T19:48:53.100Z").unwrap();
        assert!((t - 1_793_648_933.1).abs() < 1e-6, "{t}");
        assert_eq!(parse_utc("2000-02-29T00:00:00Z"), Some(951_782_400.0));
        assert_eq!(parse_utc("2026-11-02T19:48:53"), None);
        assert_eq!(parse_utc("2026-13-02T19:48:53Z"), None);
        // Out-of-range years take the backoff instead of overflowing.
        assert_eq!(parse_utc("9223372036854775807-01-01T00:00:00Z"), None);
        assert_eq!(parse_utc("-5-01-01T00:00:00Z"), None);
        assert_eq!(parse_utc("10000-01-01T00:00:00Z"), None);
        assert_eq!(parse_utc("2026-11-02T-1:48:53Z"), None);
    }

    #[test]
    fn retry_after_takes_seconds_or_an_http_date() {
        assert_eq!(retry_after_seconds("120"), Some(120));
        assert_eq!(retry_after_seconds(" 3 "), Some(3));
        assert_eq!(
            parse_http_date("Sun, 06 Nov 1994 08:49:37 GMT"),
            Some(784_111_777.0)
        );
        assert_eq!(
            retry_after_seconds("Sun, 06 Nov 1994 08:49:37 GMT"),
            Some(0)
        );
        assert_eq!(
            retry_after_seconds("Fri, 01 Jan 2999 00:00:00 GMT").map(|s| s > 60),
            Some(true)
        );
        assert_eq!(retry_after_seconds("soon"), None);
        assert_eq!(retry_after_seconds("Sun, 06 Foo 1994 08:49:37 GMT"), None);
        assert_eq!(retry_after_seconds("-1"), None);
    }

    #[test]
    fn an_http_date_retry_after_on_either_side_of_the_cutoff() {
        let at = |secs: u64| {
            let t = std::time::SystemTime::now() + Duration::from_secs(secs);
            httpdate(t)
        };
        let mut e = err(503);
        e.retry_after = retry_after_seconds(&at(30));
        let wait = wait_before_retry(&e, 0).expect("retried");
        assert!(
            wait <= Duration::from_secs(31) && wait >= Duration::from_secs(29),
            "{wait:?}"
        );
        e.retry_after = retry_after_seconds(&at(300));
        assert_eq!(wait_before_retry(&e, 0), None);
    }

    fn httpdate(t: std::time::SystemTime) -> String {
        let secs = t.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
        let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let y = yoe + era * 400 + i64::from(m <= 2);
        const MONTHS: [&str; 12] = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        format!(
            "Mon, {d:02} {} {y} {:02}:{:02}:{:02} GMT",
            MONTHS[(m - 1) as usize],
            rem / 3600,
            rem % 3600 / 60,
            rem % 60
        )
    }

    #[test]
    fn backoff_doubles_up_to_the_cap_with_a_little_jitter() {
        for (retry, base_ms) in [
            (0, 500),
            (1, 1000),
            (2, 2000),
            (3, 4000),
            (4, 8000),
            (30, 8000),
            (99, 8000),
        ] {
            let ms = backoff(retry).as_millis();
            assert!(ms >= base_ms && ms <= base_ms * 5 / 4, "{retry}: {ms}");
        }
    }

    #[test]
    fn labels() {
        assert_eq!(failure_label(&err(503)), "HTTP 503");
        let t = ApiError {
            transport: true,
            timeout: true,
            ..Default::default()
        };
        assert_eq!(failure_label(&t), "timeout");
        assert_eq!(wait_label(Duration::from_millis(500)), "0.5s");
        assert_eq!(wait_label(Duration::from_millis(1040)), "1s");
        assert_eq!(wait_label(Duration::from_secs(3)), "3s");
    }

    #[tokio::test]
    async fn run_stops_on_success_on_a_final_error_and_after_the_retries() {
        // Fails twice with a 503, then succeeds.
        let mut notices = Vec::new();
        let out: Result<u32, ApiError> = run(
            2,
            |n| async move {
                if n < 3 {
                    Err(ApiError {
                        status: 503,
                        retry_after: Some(0),
                        ..Default::default()
                    })
                } else {
                    Ok(n)
                }
            },
            |e| e,
            |_, _, next, total| notices.push((next, total)),
        )
        .await;
        assert_eq!(out.ok(), Some(3));
        assert_eq!(notices, [(2, 3), (3, 3)]);

        // Out of retries: the error says how many attempts were sent.
        let out: Result<(), ApiError> = run(
            1,
            |_| async {
                Err(ApiError {
                    status: 500,
                    retry_after: Some(0),
                    ..Default::default()
                })
            },
            |e| e,
            |_, _, _, _| {},
        )
        .await;
        assert_eq!(out.err().map(|e| e.attempts), Some(2));

        // Not retryable: one attempt.
        let out: Result<(), ApiError> =
            run(5, |_| async { Err(err(400)) }, |e| e, |_, _, _, _| {}).await;
        assert_eq!(out.err().map(|e| e.attempts), Some(1));

        // --retries 0: one attempt even for a retryable error.
        let out: Result<(), ApiError> =
            run(0, |_| async { Err(err(503)) }, |e| e, |_, _, _, _| {}).await;
        assert_eq!(out.err().map(|e| e.attempts), Some(1));
    }
}
