use serde_json::json;
use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::api::ApiError;
use crate::config;
use crate::constants::{GITHUB_REPO, UPDATE_CHECK_INTERVAL_SECONDS};

pub fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// A version as it sorts: its numbers, then release over prerelease
/// (`0.9.0` > `0.9.0-rc.1`, as in SemVer). Build metadata (`+...`) is
/// ignored; two prereleases of the same numbers count as equal.
fn parse_version(v: &str) -> Option<(Vec<u32>, bool)> {
    let v = v.strip_prefix('v').unwrap_or(v);
    let v = v.split_once('+').map_or(v, |(core, _)| core);
    let (core, pre) = match v.split_once('-') {
        Some((core, pre)) if !pre.is_empty() => (core, true),
        Some(_) => return None,
        None => (v, false),
    };
    let numbers = core
        .split('.')
        .map(|part| part.parse::<u32>().ok())
        .collect::<Option<Vec<u32>>>()?;
    Some((numbers, !pre))
}

pub fn is_newer(latest: &str, current: &str) -> bool {
    match (parse_version(latest), parse_version(current)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

/// Now, in Unix seconds.
pub fn now_epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// The package manager that owns this executable, by its path: npm or
/// Homebrew. `None` for the installer script and everything else.
pub fn package_manager_install() -> Option<InstallMethod> {
    let exe = std::env::current_exe().ok()?;
    package_manager_of(&exe.to_string_lossy())
}

/// npm comes first: with Homebrew's Node, global npm packages live under
/// `/opt/homebrew/lib/node_modules`, which is not a Homebrew formula.
fn package_manager_of(exe: &str) -> Option<InstallMethod> {
    let path = exe.replace('\\', "/");
    // The npm package keeps the binary inside its own folder, under
    // `node_modules/.bin_real`.
    if path.contains("/@keenable/cli/") {
        Some(InstallMethod::Npm)
    } else if path.contains("/Cellar/")
        || path.contains("/homebrew/")
        || path.contains("/linuxbrew/")
    {
        Some(InstallMethod::Homebrew)
    } else {
        None
    }
}

/// Command to suggest in the update notification. Homebrew and npm installs
/// cannot self-update (no install receipt), so they get their own command.
pub fn update_hint() -> String {
    package_manager_install()
        .unwrap_or(InstallMethod::Installer)
        .update_command()
}

/// How Homebrew installs update.
const BREW_UPGRADE: &str = "brew update && brew upgrade keenable-cli";

/// How the npm install at this executable path updates: a copy npx cached, a
/// project's dependency (npm's `node_modules` sits next to a `package.json`) or
/// a global install. `is_file` looks for that `package.json`. A global install
/// of the alias `keenable-cli` (npm/keenable-cli) holds this package inside it
/// and updates by its own name: npm refuses a second owner of `keenable`.
fn npm_update_command(exe: &str, is_file: impl Fn(&str) -> bool) -> &'static str {
    let path = exe.replace('\\', "/");
    let owner = path.split("/node_modules/").next().unwrap_or_default();
    if path.contains("/_npx/") {
        "npx @keenable/cli@latest"
    } else if path.contains("/node_modules/") && is_file(&format!("{owner}/package.json")) {
        "npm install @keenable/cli@latest"
    } else if path.contains("/node_modules/keenable-cli/node_modules/") {
        "npm install -g keenable-cli@latest"
    } else {
        "npm install -g @keenable/cli@latest"
    }
}

/// The installer one-liner for this platform: installs (or reinstalls) the
/// latest release. It runs the script only once `curl` has downloaded all of
/// it, and fails otherwise: `sh` on empty input exits 0 (CLI-13), and a
/// download that breaks off could run in part.
fn installer_command() -> &'static str {
    if cfg!(windows) {
        "powershell -c \"irm https://github.com/keenableai/keenable-cli/releases/latest/download/keenable-cli-installer.ps1 | iex\""
    } else {
        r#"sh -c 's=$(curl --proto "=https" --tlsv1.2 -LsSf https://github.com/keenableai/keenable-cli/releases/latest/download/keenable-cli-installer.sh) && printf %s "$s" | sh'"#
    }
}

/// Command to suggest when `keenable update` can't run: the package
/// manager's for a Homebrew or npm install, else the installer one-liner.
pub fn install_hint() -> String {
    package_manager_install()
        .unwrap_or(InstallMethod::Other)
        .update_command()
}

/// How this binary was installed, which decides how it updates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallMethod {
    /// The Keenable installer script: its receipt is for this executable,
    /// so `keenable update` works.
    Installer,
    /// Homebrew: updates through brew.
    Homebrew,
    /// The npm package `@keenable/cli`: updates through npm.
    Npm,
    /// Anything else (cargo, a copied binary, a receipt for another path):
    /// it can't self-update, so the installer reinstalls it.
    Other,
}

impl InstallMethod {
    /// The `install_method` value in `keenable update --check --json`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Installer => "installer",
            Self::Homebrew => "homebrew",
            Self::Npm => "npm",
            Self::Other => "other",
        }
    }

    /// The command that updates an install made this way.
    pub fn update_command(self) -> String {
        match self {
            Self::Installer => "keenable update".to_string(),
            Self::Homebrew => BREW_UPGRADE.to_string(),
            Self::Npm => {
                let exe = std::env::current_exe().unwrap_or_default();
                npm_update_command(&exe.to_string_lossy(), |p| {
                    std::path::Path::new(p).is_file()
                })
                .to_string()
            }
            Self::Other => installer_command().to_string(),
        }
    }
}

/// What `keenable update --check` reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckReport {
    pub current: String,
    pub latest: String,
    pub update_available: bool,
    pub install_method: InstallMethod,
}

impl CheckReport {
    pub fn new(current: &str, latest: &str, install_method: InstallMethod) -> Self {
        CheckReport {
            current: current.to_string(),
            latest: latest.to_string(),
            update_available: is_newer(latest, current),
            install_method,
        }
    }

    /// The machine-readable report, in this key order.
    pub fn to_value(&self) -> serde_json::Value {
        json!({
            "current": self.current,
            "latest": self.latest,
            "update_available": self.update_available,
            "install_method": self.install_method.as_str(),
            "update_command": self.install_method.update_command(),
        })
    }
}

const RELEASES_HOST: &str = "api.github.com";

fn latest_release_url() -> String {
    format!(
        "https://{}/repos/{}/releases/latest",
        RELEASES_HOST, GITHUB_REPO
    )
}

fn releases_hint() -> String {
    format!(
        "Retry later, or see https://github.com/{}/releases.",
        GITHUB_REPO
    )
}

/// Why `fetch_tag` failed, kept raw so the background notification check,
/// which drops it, doesn't build an `ApiError`.
enum FetchFailure {
    /// `SSL_CERT_FILE` is unusable.
    CertFile(crate::net::CertFileError),
    /// No HTTP answer, or an unreadable body.
    Transport(reqwest::Error),
    /// GitHub answered with a non-2xx status; `rate_limited` when it says
    /// so (429, or 403 with `x-ratelimit-remaining: 0`).
    Status {
        status: reqwest::StatusCode,
        rate_limited: bool,
    },
    /// The latest release has no `tag_name`.
    NoTag,
    /// `tag_name` is not a version this CLI can compare (e.g. "nightly").
    BadTag(String),
}

/// The latest release's notes. GitHub resolves `releases/latest` itself, so
/// the link never depends on how a tag is spelled and no text from the
/// network goes into it.
pub fn release_notes_url() -> String {
    format!("https://github.com/{GITHUB_REPO}/releases/latest")
}

/// The tag of the latest GitHub release at `url`, without its `v`.
/// `explicit`: `update --check`, whose client `-v` reports; the background
/// notification check stays quiet, so it never takes the one `Proxy:` line
/// that belongs to the command being run.
async fn fetch_tag(url: &str, explicit: bool) -> Result<String, FetchFailure> {
    let builder = if explicit {
        crate::net::client_builder_for(url)
    } else {
        crate::net::quiet_client_builder()
    };
    let client = builder
        .map_err(FetchFailure::CertFile)?
        .user_agent("keenable-cli")
        .build()
        .map_err(FetchFailure::Transport)?;
    let resp = client
        .get(url)
        .timeout(std::time::Duration::from_secs(5))
        .send()
        .await
        .map_err(FetchFailure::Transport)?;
    let status = resp.status();
    if !status.is_success() {
        let out_of_calls = resp
            .headers()
            .get("x-ratelimit-remaining")
            .is_some_and(|v| v.as_bytes() == b"0");
        return Err(FetchFailure::Status {
            status,
            rate_limited: status.as_u16() == 429 || (status.as_u16() == 403 && out_of_calls),
        });
    }
    let data: serde_json::Value = resp.json().await.map_err(FetchFailure::Transport)?;
    let tag = data["tag_name"].as_str().ok_or(FetchFailure::NoTag)?.trim();
    let version = tag.strip_prefix('v').unwrap_or(tag);
    // Only a comparable version counts: anything else would read as "up to
    // date" and go into the notification cache.
    if parse_version(version).is_none() {
        return Err(FetchFailure::BadTag(tag.to_string()));
    }
    Ok(version.to_string())
}

/// An HTTP error or unusable answer from the GitHub releases API. It counts
/// as a transport failure (exit 7): GitHub didn't give us the version.
fn github_error(message: String, hint: String) -> ApiError {
    ApiError {
        error: "Couldn't get the latest version from GitHub".into(),
        message: Some(message),
        transport_hint: Some(hint),
        transport: true,
        ..Default::default()
    }
}

/// The tag of the latest GitHub release, without its `v`. The error exits
/// 7 when GitHub didn't answer with it, 1 for an unusable SSL_CERT_FILE.
pub async fn fetch_latest_release() -> Result<String, Box<ApiError>> {
    fetch_latest(true).await
}

/// The latest released version for `keenable doctor`, without writing
/// anything: the cached version while the cache is fresh, else fetched from
/// GitHub with a quiet client (doctor reports the proxy itself). The error
/// says why it is unknown.
pub async fn latest_version_readonly() -> Result<String, Box<ApiError>> {
    if let Some(cache_file) = config::update_check_file()
        && let CacheState {
            fresh: true,
            fetched: true,
            version: Some(cached),
        } = read_cache(&cache_file)
    {
        return Ok(cached);
    }
    fetch_latest(false).await
}

/// `fetch_latest_release`; `explicit` as for `fetch_tag`.
async fn fetch_latest(explicit: bool) -> Result<String, Box<ApiError>> {
    let url = latest_release_url();
    let err = |failure| -> ApiError {
        match failure {
            FetchFailure::CertFile(e) => e.into(),
            FetchFailure::Transport(e) => ApiError::from_transport_at(&e, &url),
            FetchFailure::Status {
                status,
                rate_limited,
            } => {
                let hint = if rate_limited {
                    "GitHub limits how often one IP address can call its API. Retry later.".into()
                } else {
                    releases_hint()
                };
                github_error(
                    format!("HTTP {} from {}", status.as_u16(), RELEASES_HOST),
                    hint,
                )
            }
            FetchFailure::NoTag => {
                github_error("the latest release has no tag_name".into(), releases_hint())
            }
            FetchFailure::BadTag(tag) => github_error(
                format!(
                    "the latest release's tag {:?} is not a version",
                    crate::ui::one_line(&tag)
                ),
                releases_hint(),
            ),
        }
    };
    fetch_tag(&url, explicit)
        .await
        .map_err(|failure| Box::new(err(failure)))
}

/// What the update-check cache holds.
#[derive(Debug, Default, PartialEq)]
struct CacheState {
    /// Written less than an hour ago.
    fresh: bool,
    /// The last check fetched `version` from GitHub; false when it failed
    /// and carried an older version over (or for a cache from a CLI that
    /// didn't record it), so the version is not confirmed.
    fetched: bool,
    version: Option<String>,
}

/// Read the update-check cache.
fn read_cache(cache_file: &std::path::Path) -> CacheState {
    let Ok(cache) = fs::read_to_string(cache_file)
        .map_err(drop)
        .and_then(|c| serde_json::from_str::<serde_json::Value>(&c).map_err(drop))
    else {
        return CacheState::default();
    };
    let last_check = cache["last_check"].as_u64().unwrap_or(0);
    CacheState {
        // saturating: a clock step backwards must not wrap into "stale"
        fresh: now_epoch().saturating_sub(last_check) < UPDATE_CHECK_INTERVAL_SECONDS,
        fetched: cache["fetched"].as_bool().unwrap_or(false),
        version: cache["latest_version"].as_str().map(String::from),
    }
}

/// Save a check's outcome for `check_for_update`: `latest` is the fetched
/// version when `fetched`, else the previously cached version.
fn write_cache(cache_file: &std::path::Path, latest: Option<&str>, fetched: bool) {
    let cache = json!({
        "last_check": now_epoch(),
        "latest_version": latest,
        "fetched": fetched,
    });
    if config::ensure_private_config_dir().is_ok() {
        config::atomic_write(
            cache_file,
            &serde_json::to_string(&cache).unwrap_or_default(),
            false,
        )
        .ok();
    }
}

/// Refresh the update-check cache with a freshly fetched version, so the
/// next notification check doesn't fetch it again.
pub fn record_latest_version(latest: &str) {
    if let Some(cache_file) = config::update_check_file() {
        write_cache(&cache_file, Some(latest), true);
    }
}

/// A newer released version than this one, if any, for the update notice:
/// cached for an hour, and a failed fetch counts as none.
pub async fn check_for_update() -> Option<String> {
    let cache_file = config::update_check_file()?;

    let CacheState {
        fresh,
        version: cached_version,
        ..
    } = read_cache(&cache_file);
    if fresh {
        let cached = cached_version?;
        return is_newer(&cached, current_version()).then_some(cached);
    }

    let latest = fetch_tag(&latest_release_url(), false).await.ok();

    // Record the attempt even on failure — otherwise an unreachable GitHub
    // (firewall, rate limit) re-adds the 5s fetch to every single command.
    write_cache(
        &cache_file,
        latest.as_deref().or(cached_version.as_deref()),
        latest.is_some(),
    );

    let latest = latest?;
    if is_newer(&latest, current_version()) {
        Some(latest)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_fetched_version_is_confirmed() {
        let dir = std::env::temp_dir().join(format!(
            "keenable-update-cache-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join(".update_check");
        let write = |body: serde_json::Value| fs::write(&file, body.to_string()).unwrap();
        let now = now_epoch();
        write(json!({"last_check": now, "latest_version": "1.2.3", "fetched": true}));
        let state = read_cache(&file);
        assert!(state.fresh && state.fetched);
        assert_eq!(state.version.as_deref(), Some("1.2.3"));
        // A failed fetch carries the old version over: fresh, not confirmed.
        write(json!({"last_check": now, "latest_version": "1.2.3", "fetched": false}));
        assert!(!read_cache(&file).fetched);
        // A cache from an older CLI doesn't say: not confirmed either.
        write(json!({"last_check": now, "latest_version": "1.2.3"}));
        assert!(!read_cache(&file).fetched);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn parses_plain_and_v_prefixed() {
        assert_eq!(parse_version("1.2.3"), Some((vec![1, 2, 3], true)));
        assert_eq!(parse_version("v0.1.20"), Some((vec![0, 1, 20], true)));
        assert_eq!(parse_version("0.9.0-rc.1"), Some((vec![0, 9, 0], false)));
        assert_eq!(parse_version("0.9.0+build.5"), Some((vec![0, 9, 0], true)));
        assert_eq!(parse_version("0.9.0-"), None);
    }

    #[test]
    fn a_release_is_newer_than_its_prerelease() {
        assert!(is_newer("0.9.0", "0.9.0-rc.1"));
        assert!(!is_newer("0.9.0-rc.1", "0.9.0"));
        assert!(is_newer("0.9.1-rc.1", "0.9.0"));
        assert!(!is_newer("0.9.0-rc.2", "0.9.0-rc.1"));
        let r = CheckReport::new("0.9.0-rc.1", "0.9.0", InstallMethod::Installer);
        assert!(r.update_available);
    }

    #[test]
    fn rejects_non_numeric() {
        assert_eq!(parse_version("1.2.x"), None);
        assert_eq!(parse_version("nightly"), None);
    }

    #[test]
    fn newer_only_when_strictly_greater() {
        assert!(is_newer("0.1.21", "0.1.20"));
        assert!(is_newer("1.0.0", "0.9.9"));
        assert!(!is_newer("0.1.20", "0.1.20")); // equal is not newer
        assert!(!is_newer("0.1.19", "0.1.20")); // older
    }

    #[test]
    fn shorter_version_compares_lexicographically() {
        // [0,2] > [0,1,20]: the minor bump wins regardless of patch length.
        assert!(is_newer("0.2", "0.1.20"));
    }

    #[test]
    fn release_notes_link_is_the_latest_release() {
        assert_eq!(
            release_notes_url(),
            "https://github.com/keenableai/keenable-cli/releases/latest"
        );
    }

    #[test]
    fn report_with_a_newer_release_says_so() {
        let r = CheckReport::new("0.6.1", "0.7.0", InstallMethod::Installer);
        assert!(r.update_available);
        assert_eq!(
            serde_json::to_string(&r.to_value()).unwrap(),
            r#"{"current":"0.6.1","latest":"0.7.0","update_available":true,"install_method":"installer","update_command":"keenable update"}"#
        );
    }

    #[test]
    fn report_when_up_to_date_or_ahead() {
        let same = CheckReport::new("0.7.0", "0.7.0", InstallMethod::Installer);
        assert!(!same.update_available);
        // A local build ahead of the latest release has nothing to update to.
        let ahead = CheckReport::new("0.8.0", "0.7.0", InstallMethod::Other);
        assert!(!ahead.update_available);
        assert_eq!(ahead.to_value()["update_available"], false);
    }

    #[test]
    fn package_manager_comes_from_the_executable_path() {
        let npm = Some(InstallMethod::Npm);
        let brew = Some(InstallMethod::Homebrew);
        for (exe, want) in [
            // Homebrew's Node: an npm package, not a formula.
            (
                "/opt/homebrew/lib/node_modules/@keenable/cli/node_modules/.bin_real/keenable",
                npm,
            ),
            (
                "/home/u/.npm/_npx/0a1b/node_modules/@keenable/cli/node_modules/.bin_real/keenable",
                npm,
            ),
            (
                r"C:\Users\u\AppData\Roaming\npm\node_modules\@keenable\cli\node_modules\.bin_real\keenable.exe",
                npm,
            ),
            (
                "/opt/homebrew/Cellar/keenable-cli/0.15.0/bin/keenable",
                brew,
            ),
            ("/home/linuxbrew/.linuxbrew/bin/keenable", brew),
            ("/home/u/.cargo/bin/keenable", None),
        ] {
            assert_eq!(package_manager_of(exe), want, "{exe}");
        }
    }

    #[test]
    fn npm_command_updates_the_copy_that_runs() {
        let bin = "node_modules/@keenable/cli/node_modules/.bin_real/keenable";
        let command = |root: &str, manifest: &str| {
            npm_update_command(&format!("{root}/{bin}"), |p| p == manifest)
        };
        assert_eq!(
            command("/usr/local/lib", ""),
            "npm install -g @keenable/cli@latest"
        );
        assert_eq!(
            command("/home/u/app", "/home/u/app/package.json"),
            "npm install @keenable/cli@latest"
        );
        // npx keeps a package.json in its cache folder too.
        assert_eq!(
            command(
                "/home/u/.npm/_npx/0a1b",
                "/home/u/.npm/_npx/0a1b/package.json"
            ),
            "npx @keenable/cli@latest"
        );
        assert_eq!(
            npm_update_command(&format!(r"C:\app\{}", bin.replace('/', r"\")), |p| p
                == "C:/app/package.json"),
            "npm install @keenable/cli@latest"
        );
        // The alias package, installed globally.
        assert_eq!(
            command("/usr/local/lib/node_modules/keenable-cli", ""),
            "npm install -g keenable-cli@latest"
        );
        assert_eq!(
            npm_update_command(
                r"C:\Users\u\AppData\Roaming\npm\node_modules\keenable-cli\node_modules\@keenable\cli\node_modules\.bin_real\keenable.exe",
                |_| false
            ),
            "npm install -g keenable-cli@latest"
        );
    }

    #[test]
    fn report_command_follows_the_install_method() {
        let brew = CheckReport::new("0.6.1", "0.7.0", InstallMethod::Homebrew);
        assert_eq!(brew.to_value()["install_method"], "homebrew");
        assert_eq!(
            brew.to_value()["update_command"],
            "brew update && brew upgrade keenable-cli"
        );
        let npm = CheckReport::new("0.6.1", "0.7.0", InstallMethod::Npm);
        assert_eq!(npm.to_value()["install_method"], "npm");
        assert_eq!(
            npm.to_value()["update_command"],
            "npm install -g @keenable/cli@latest"
        );
        let other = CheckReport::new("0.6.1", "0.7.0", InstallMethod::Other);
        assert_eq!(other.to_value()["install_method"], "other");
        let command = other.install_method.update_command();
        assert!(command.contains("keenable-cli-installer"), "{command}");
    }

    #[test]
    fn report_keeps_an_unparseable_latest_but_never_offers_it() {
        let r = CheckReport::new("0.6.1", "nightly", InstallMethod::Installer);
        assert_eq!(r.latest, "nightly");
        assert!(!r.update_available);
    }

    #[test]
    fn github_errors_exit_7_and_cert_file_errors_exit_1() {
        assert_eq!(github_error("x".into(), releases_hint()).exit_code(), 7);
        let cert: ApiError = crate::net::CertFileError {
            path: "ca.pem".into(),
            reason: "unreadable".into(),
        }
        .into();
        assert_eq!(cert.exit_code(), 1);
    }

    #[test]
    fn unparseable_is_never_newer() {
        assert!(!is_newer("garbage", "0.1.20"));
        assert!(!is_newer("0.1.21", "garbage"));
    }
}
