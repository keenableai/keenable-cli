use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

/// Home directory keenable resolves all of its file paths against.
///
/// Honors the `KEENABLE_HOME` environment variable when set, falling back to
/// the OS home directory otherwise. The override is what lets the e2e suite
/// isolate each run under a temp dir on every platform — notably Windows,
/// where `dirs::home_dir()` queries the real user profile and ignores `HOME`.
/// Every place that needs the user's home goes through here so the override is
/// honored consistently across config, daemon, and MCP client paths.
pub fn home_dir() -> Option<PathBuf> {
    home_override().or_else(dirs::home_dir)
}

/// `KEENABLE_HOME`, when set and not empty.
fn home_override() -> Option<PathBuf> {
    std::env::var_os("KEENABLE_HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
}

/// The home directory, or exit 1 with the fix: a container or service
/// account can run with no `HOME` and no passwd entry, and that must be a
/// clear error, not a panic.
pub const NO_HOME: &str = "Cannot determine your home directory";
pub const NO_HOME_HINT: &str =
    "Set HOME, or set KEENABLE_HOME to the directory keenable should keep its .keenable folder in.";

pub fn require_home_dir() -> PathBuf {
    home_dir().unwrap_or_else(|| {
        crate::ui::error(NO_HOME);
        crate::ui::hint(NO_HOME_HINT);
        eprintln!();
        std::process::exit(1);
    })
}

fn config_dir() -> PathBuf {
    require_home_dir().join(".keenable")
}

/// Create `~/.keenable` if needed and keep it private to the user: it holds
/// the API key and the daemon socket. Best effort on the mode (a directory
/// owned by someone else can't be changed); a no-op for the mode on Windows.
pub fn ensure_private_config_dir() -> std::io::Result<PathBuf> {
    let dir = config_dir();
    fs::create_dir_all(&dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = fs::metadata(&dir)
            && meta.permissions().mode() & 0o077 != 0
        {
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).ok();
        }
    }
    Ok(dir)
}

fn config_file() -> PathBuf {
    config_dir().join("config.json")
}

/// The config file's path as people know it: `~/.keenable/config.json`,
/// or the real path when `KEENABLE_HOME` moves it.
pub fn config_file_shown() -> String {
    keenable_file_shown("config.json")
}

/// A file under `~/.keenable` as messages show it: `~/.keenable/<name>`, or
/// the full path under a `KEENABLE_HOME` override.
pub fn keenable_file_shown(name: &str) -> String {
    match home_override() {
        Some(_) => config_dir().join(name).display().to_string(),
        None => format!("~/.keenable/{name}"),
    }
}

fn credentials_file() -> PathBuf {
    config_dir().join("credentials.json")
}

fn read_json(path: &PathBuf) -> Value {
    match fs::read_to_string(path) {
        Ok(content) => serde_json::from_str(&content).unwrap_or(Value::Object(Default::default())),
        Err(_) => Value::Object(Default::default()),
    }
}

/// Parse the config for a read-modify-write. A missing or empty file is an
/// empty config; a file that exists but is not a JSON object is an error, so
/// a write never silently replaces it (and the API key in it) with `{}`.
fn parse_config_for_write(content: Option<&str>) -> Result<Value, String> {
    let content = match content {
        Some(c) if !c.trim().is_empty() => c,
        _ => return Ok(Value::Object(Default::default())),
    };
    match serde_json::from_str::<Value>(content) {
        Ok(v) if v.is_object() => Ok(v),
        Ok(_) => Err("it is not a JSON object".to_string()),
        Err(e) => Err(format!("it is not valid JSON ({e})")),
    }
}

/// The config, or why it can't be used: a file that can't be read or isn't
/// a JSON object (a missing file is an empty config). `get_config` treats
/// those as empty, which is fine for defaults but not for a report.
pub fn read_config_checked() -> Result<Value, (PathBuf, String)> {
    let path = config_file();
    let content = match fs::read_to_string(&path) {
        Ok(c) => Some(c),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err((path, format!("it could not be read ({e})"))),
    };
    parse_config_for_write(content.as_deref()).map_err(|why| (path, why))
}

/// Exit 1 now if a later write to config.json would be refused, before a
/// command does anything that can't be undone (provisioning a key).
pub fn ensure_config_writable() {
    if let Err((path, why)) = read_config_checked() {
        exit_config_error(&path, &why);
    }
}

/// Why config.json can't be changed, for callers that report it themselves
/// (`login --non-interactive` / `--complete` print it as JSON).
#[derive(Debug)]
pub enum ConfigError {
    /// The file can't be read or is not a JSON object: never overwritten.
    Refused(PathBuf, String),
    /// Writing it failed.
    Write(PathBuf, std::io::Error),
}

impl ConfigError {
    pub fn message(&self) -> String {
        match self {
            ConfigError::Refused(path, why) => config_error_message(path, why),
            ConfigError::Write(path, e) => format!("Failed to write {}: {}", path.display(), e),
        }
    }

    /// Print the error the way the human-facing commands do and exit 1.
    fn exit(&self) -> ! {
        match self {
            ConfigError::Refused(path, why) => exit_config_error(path, why),
            ConfigError::Write(..) => {
                crate::ui::error(&self.message());
                eprintln!();
                std::process::exit(1);
            }
        }
    }
}

/// Whether config.json can take a write now: it parses (as
/// `ensure_config_writable` checks) and a file can be created next to where
/// the write lands (the link's target for a symlink). Creates `~/.keenable`
/// when missing. For a command that is about to get a key it must not lose.
pub fn check_config_writable() -> Result<(), ConfigError> {
    read_config_checked().map_err(|(path, why)| ConfigError::Refused(path, why))?;
    let target = write_target(&config_file());
    let dir = target.parent().unwrap_or(Path::new("."));
    let mut probe_name = target.file_name().unwrap_or_default().to_os_string();
    probe_name.push(format!(".{}.probe", std::process::id()));
    let probe = dir.join(probe_name);
    ensure_private_config_dir()
        .and_then(|_| fs::create_dir_all(dir))
        .and_then(|()| {
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&probe)
        })
        .map(|_| {
            fs::remove_file(&probe).ok();
        })
        .map_err(|e| ConfigError::Write(target, e))
}

/// Exit 1 now unless config.json can take a write (`check_config_writable`):
/// before a command changes files whose rollback records go there.
pub fn ensure_config_can_be_written() {
    if let Err(e) = check_config_writable() {
        e.exit();
    }
}

pub const CONFIG_ERROR_HINT: &str = "Fix the file, or delete it and run keenable login again.";

fn config_error_message(path: &Path, why: &str) -> String {
    format!("Not changing {}: {}", path.display(), why)
}

fn exit_config_error(path: &Path, why: &str) -> ! {
    crate::ui::error(&config_error_message(path, why));
    crate::ui::hint(CONFIG_ERROR_HINT);
    eprintln!();
    std::process::exit(1);
}

/// The file a write to `path` should land in: the link's target when `path`
/// is a symlink (dotfile managers link client configs into a repo), so the
/// link survives and the real file is the one updated.
fn write_target(path: &Path) -> PathBuf {
    let is_link = fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false);
    if !is_link {
        return path.to_path_buf();
    }
    if let Ok(real) = fs::canonicalize(path) {
        return real;
    }
    // Dangling link: write where it points, one hop.
    match fs::read_link(path) {
        Ok(target) if target.is_absolute() => target,
        Ok(target) => path.parent().unwrap_or(Path::new(".")).join(target),
        Err(_) => path.to_path_buf(),
    }
}

/// Atomically replace `path` with `content`: write a uniquely-named temp file
/// in the same directory, then rename, so concurrent readers see either the
/// old or the new file, never a partial one. With `restrict`, the temp is
/// created 0600 (for files holding secrets); otherwise the destination's
/// existing permissions are preserved.
pub fn atomic_write(path: &Path, content: &str, restrict: bool) -> std::io::Result<()> {
    // `restrict` only governs Unix file modes (0o600); Windows has no equivalent.
    #[cfg(not(unix))]
    let _ = restrict;
    let path = &write_target(path);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    // Unique temp name — concurrent writers must not clobber each other's temp.
    let mut tmp_name = path.file_name().unwrap_or_default().to_os_string();
    tmp_name.push(format!(".{}.tmp", std::process::id()));
    let tmp = path.with_file_name(tmp_name);

    let result = (|| {
        // create_new: never write through a file or symlink someone else
        // left at the temp name. A leftover from a crashed run with the same
        // pid is removed (remove_file does not follow links) and retried once.
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        if restrict {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        {
            use std::io::Write;
            let mut f = match opts.open(&tmp) {
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    fs::remove_file(&tmp)?;
                    opts.open(&tmp)?
                }
                other => other?,
            };
            f.write_all(content.as_bytes())?;
            f.sync_all().ok();
        }
        #[cfg(unix)]
        if !restrict && let Ok(meta) = fs::metadata(path) {
            fs::set_permissions(&tmp, meta.permissions()).ok();
        }
        let renamed = fs::rename(&tmp, path);
        // Windows refuses to replace a destination that's locked or
        // read-only; fall back to remove + rename (brief non-atomic window).
        #[cfg(windows)]
        let renamed = renamed.or_else(|_| {
            fs::remove_file(path)?;
            fs::rename(&tmp, path)
        });
        renamed
    })();
    if result.is_err() {
        fs::remove_file(&tmp).ok();
    }
    result
}

fn write_json(path: &Path, data: &Value) -> Result<(), ConfigError> {
    let content = serde_json::to_string_pretty(data).unwrap();
    // restrict: the config holds API keys — never world-readable, even briefly
    ensure_private_config_dir()
        .and_then(|_| atomic_write(path, &content, true))
        .map_err(|e| ConfigError::Write(path.to_path_buf(), e))
}

pub fn get_config() -> Value {
    read_json(&config_file())
}

/// Read-modify-write of the config object. Refuses (exit 1) to touch a
/// config file that exists but can't be parsed.
fn update_config(change: impl FnOnce(&mut serde_json::Map<String, Value>)) {
    try_update_config(change).unwrap_or_else(|e| e.exit())
}

/// `update_config` that returns the error instead of exiting.
fn try_update_config(
    change: impl FnOnce(&mut serde_json::Map<String, Value>),
) -> Result<(), ConfigError> {
    // Two commands updating the config at once (say, logins for two API
    // bases) must not both read the old file: the later write would drop
    // the earlier one's change. The lock is released when `_lock` drops.
    let _lock = lock_config();
    let mut config =
        read_config_checked().map_err(|(path, why)| ConfigError::Refused(path, why))?;
    if let Value::Object(map) = &mut config {
        change(map);
    }
    write_json(&config_file(), &config)
}

/// An exclusive lock on `config.json.lock`, held for a read-modify-write of
/// the config. Best effort: when the lock file can't be created or locked,
/// the update goes ahead unlocked, as it did before locking existed.
fn lock_config() -> Option<fs::File> {
    ensure_private_config_dir().ok()?;
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(config_dir().join("config.json.lock"))
        .ok()?;
    file.lock().ok()?;
    Some(file)
}

pub fn set_config_value(key: &str, value: Value) {
    update_config(|map| {
        map.insert(key.to_string(), value);
    });
}

pub fn remove_config_value(key: &str) {
    update_config(|map| {
        map.remove(key);
    });
}

/// The key for the production API. Every key saved before keys were bound
/// to a base lives here, and production keys keep living here.
const API_KEY: &str = "api_key";
/// Keys for other API bases (`KEENABLE_API_URL` overrides), by base. Kept
/// apart from `api_key` so logging in under an override never replaces the
/// production key.
const API_KEYS: &str = "api_keys";

/// The stored API key, as seen from the API base this process talks to.
#[derive(Debug, PartialEq)]
pub enum StoredKey {
    None,
    Usable(String),
    /// No key for this base, but the production key exists. It is never
    /// sent here: `KEENABLE_API_URL` can come from anything that sets
    /// environment variables, and must not be able to redirect the key.
    OtherBase {
        saved_for: String,
    },
}

fn non_empty_key(v: &Value) -> Option<String> {
    v.as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

fn is_production(base: &str) -> bool {
    same_base(base, crate::constants::DEFAULT_API_BASE_URL)
}

/// The key saved for `base`, if any.
fn key_for_base(config: &Value, base: &str) -> Option<String> {
    if is_production(base) {
        return non_empty_key(&config[API_KEY]);
    }
    config[API_KEYS]
        .as_object()?
        .iter()
        .find(|(saved_for, _)| same_base(saved_for, base))
        .and_then(|(_, key)| non_empty_key(key))
}

/// Pure for unit tests. Keys are trimmed on save AND read (read covers
/// configs written by older versions or by hand): stray whitespace breaks
/// HTTP header building.
fn stored_key_for(config: &Value, current_base: &str) -> StoredKey {
    if let Some(key) = key_for_base(config, current_base) {
        return StoredKey::Usable(key);
    }
    // Under an override with only a production key, say so rather than go
    // anonymous: the user would otherwise not notice their key isn't used.
    if !is_production(current_base) && non_empty_key(&config[API_KEY]).is_some() {
        return StoredKey::OtherBase {
            saved_for: crate::constants::DEFAULT_API_BASE_URL.to_string(),
        };
    }
    StoredKey::None
}

/// The stored key if it was saved for `base`. configure-mcp writes the
/// production MCP URL whatever `KEENABLE_API_URL` says, so it asks for the
/// production key here rather than the current base's.
pub fn api_key_for(base: &str) -> Option<String> {
    match stored_key_for(&get_config(), base) {
        StoredKey::Usable(key) => Some(key),
        _ => None,
    }
}

/// Two API bases name the same API: equal scheme, host and port (so
/// `HTTPS://API.keenable.ai:443` is production) and the same path prefix.
fn same_base(a: &str, b: &str) -> bool {
    let parse = |s: &str| reqwest::Url::parse(s.trim().trim_end_matches('/')).ok();
    match (parse(a), parse(b)) {
        (Some(a), Some(b)) => {
            a.scheme() == b.scheme()
                && a.host_str() == b.host_str()
                && a.port_or_known_default() == b.port_or_known_default()
                && a.path().trim_end_matches('/') == b.path().trim_end_matches('/')
        }
        _ => a == b,
    }
}

pub fn stored_key() -> StoredKey {
    stored_key_in(&get_config())
}

/// The API bases other than `base` that have a saved key, production
/// first. For reporting only: these keys are never sent to `base`.
pub fn bases_with_keys_other_than(config: &Value, base: &str) -> Vec<String> {
    let production = crate::constants::DEFAULT_API_BASE_URL;
    let production_key = non_empty_key(&config[API_KEY]).map(|_| production.to_string());
    let overrides = config[API_KEYS]
        .as_object()
        .into_iter()
        .flatten()
        // A hand-edited entry that is not a valid base (a password in the
        // URL, say) is never echoed.
        .filter(|(saved_for, key)| {
            non_empty_key(key).is_some()
                && !is_production(saved_for)
                && crate::api::is_valid_api_base(saved_for)
        })
        .map(|(saved_for, _)| saved_for.trim().to_string());
    production_key
        .into_iter()
        .chain(overrides)
        .filter(|saved_for| !same_base(saved_for, base))
        .collect()
}

/// `stored_key` from an already read config.
pub fn stored_key_in(config: &Value) -> StoredKey {
    // An invalid KEENABLE_API_URL matches no saved base: nothing is usable.
    let base = crate::api::resolved_api_base().unwrap_or("");
    stored_key_for(config, base)
}

/// The stored key, only when it was saved for the current API base.
pub fn get_api_key() -> Option<String> {
    match stored_key() {
        StoredKey::Usable(key) => Some(key),
        _ => None,
    }
}

/// Save `key` for the current API base: production's slot, or this
/// override's entry in `api_keys`. Keys for other bases are left alone.
/// A blank key is never saved: it would replace a working key with nothing.
/// Returns whether the key was saved.
#[must_use]
pub fn set_api_key(key: &str) -> bool {
    try_set_api_key(key).unwrap_or_else(|e| e.exit())
}

/// `set_api_key` that returns a config error instead of exiting.
pub fn try_set_api_key(key: &str) -> Result<bool, ConfigError> {
    let key = key.trim();
    if key.is_empty() {
        return Ok(false);
    }
    let base = crate::api::api_base();
    let key = Value::String(key.to_string());
    try_update_config(|map| {
        if is_production(base) {
            map.insert(API_KEY.into(), key);
            return;
        }
        let keys = map
            .entry(API_KEYS)
            .or_insert_with(|| Value::Object(Default::default()));
        if !keys.is_object() {
            *keys = Value::Object(Default::default());
        }
        if let Value::Object(keys) = keys {
            keys.retain(|saved_for, _| !same_base(saved_for, base));
            keys.insert(base.to_string(), key);
        }
    })?;
    Ok(true)
}

/// Remove the key for the current API base. Returns the other bases that
/// still have a saved key, so logout can say they were kept.
pub fn remove_api_key() -> Vec<String> {
    let base = crate::api::resolved_api_base().unwrap_or("");
    let mut kept = Vec::new();
    update_config(|map| {
        if is_production(base) {
            map.remove(API_KEY);
        } else if let Some(Value::Object(keys)) = map.get_mut(API_KEYS) {
            keys.retain(|saved_for, _| !same_base(saved_for, base));
        }
        if let Some(Value::Object(keys)) = map.get(API_KEYS) {
            if keys.is_empty() {
                map.remove(API_KEYS);
            } else {
                kept.extend(keys.keys().cloned());
            }
        }
        if !is_production(base) && map.get(API_KEY).and_then(non_empty_key).is_some() {
            kept.insert(0, crate::constants::DEFAULT_API_BASE_URL.to_string());
        }
    });
    kept
}

pub fn clear_credentials() {
    let path = credentials_file();
    if path.exists() {
        fs::remove_file(path).ok();
    }
}

pub fn get_skip_setup_confirmation() -> bool {
    get_config()["skip_setup_confirmation"]
        .as_bool()
        .unwrap_or(false)
}

pub fn set_skip_setup_confirmation(value: bool) {
    set_config_value("skip_setup_confirmation", Value::Bool(value));
}

/// The device code of a two-step login that has not finished: saved by
/// `login --non-interactive` and read by `login --complete`, so the code is
/// never a command argument, which every user of the machine can read.
#[derive(Clone, Debug, PartialEq)]
pub struct PendingLogin {
    /// Names this login in `next_step`. Not a secret: it only tells a
    /// `--complete` whether a newer `--non-interactive` replaced its login.
    pub attempt: String,
    pub device_code: String,
    /// When the code expires, in Unix seconds.
    pub expires_at: Option<u64>,
}

const PENDING_LOGIN_FILE: &str = "pending-login.json";

fn pending_login_file() -> PathBuf {
    config_dir().join(PENDING_LOGIN_FILE)
}

/// The file as messages show it.
pub fn pending_login_file_shown() -> String {
    keenable_file_shown(PENDING_LOGIN_FILE)
}

/// Save the device code that a login at `base` waits on, in place of an
/// earlier one. The file is private to the user, like config.json.
pub fn save_pending_login(base: &str, login: &PendingLogin) -> std::io::Result<()> {
    ensure_private_config_dir()?;
    let content = serde_json::json!({
        "api_base": base,
        "attempt": login.attempt,
        "device_code": login.device_code,
        "expires_at": login.expires_at,
    });
    atomic_write(&pending_login_file(), &content.to_string(), true)
}

/// The saved login at `base`: `Ok(None)` when none waits, or the saved one
/// is for another API address. A file that can't be read or is not a saved
/// login is an error, never "none waits": the code in it may still be
/// valid, and starting again would replace it. The message never quotes
/// the file.
pub fn pending_login(base: &str) -> Result<Option<PendingLogin>, String> {
    let text = match fs::read_to_string(pending_login_file()) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("Cannot read {}: {e}", pending_login_file_shown())),
    };
    let malformed = || format!("{} is not a saved login", pending_login_file_shown());
    let saved: Value = serde_json::from_str(&text).map_err(|_| malformed())?;
    let saved_for = saved["api_base"].as_str().ok_or_else(malformed)?;
    let device_code = saved["device_code"]
        .as_str()
        .map(str::trim)
        .filter(|code| !code.is_empty())
        .ok_or_else(malformed)?;
    if !same_base(saved_for, base) {
        return Ok(None);
    }
    Ok(Some(PendingLogin {
        attempt: saved["attempt"].as_str().unwrap_or_default().to_string(),
        device_code: device_code.to_string(),
        expires_at: saved["expires_at"].as_u64(),
    }))
}

/// Forget the saved login, whatever it holds. A file that is not there is
/// not an error; any other failure is, because the code stays usable.
pub fn clear_pending_login() -> std::io::Result<()> {
    match fs::remove_file(pending_login_file()) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Forget the saved login if it still holds `device_code` for the API at
/// `base`: that code was redeemed, or can no longer be. Any other file is
/// kept. A newer `--non-interactive` may have replaced it while this code
/// was polled, it may wait on another API address, and a file that can't
/// be read can't be shown to be this login's.
pub fn clear_pending_login_of(base: &str, device_code: &str) -> std::io::Result<()> {
    let holds_this_login =
        matches!(pending_login(base), Ok(Some(saved)) if saved.device_code == device_code);
    if !holds_this_login {
        return Ok(());
    }
    clear_pending_login()
}

/// None without a home directory: the update check is optional and must
/// never end a command that doesn't need one.
pub fn update_check_file() -> Option<PathBuf> {
    home_dir().map(|h| h.join(".keenable").join(".update_check"))
}

// Tools that configure-mcp itself added to Claude Code's deny list. Reset
// uses this to restore only what we changed, not denies the user set
// independently. None = no record (configs from older versions).

/// The strings in a JSON array (other items skipped); None when `v` is
/// not an array.
fn string_array(v: Option<&Value>) -> Option<Vec<String>> {
    v.and_then(Value::as_array).map(|arr| {
        arr.iter()
            .filter_map(|v| v.as_str().map(String::from))
            .collect()
    })
}

/// Append each of `items` that `list` doesn't hold yet.
fn push_missing(list: &mut Vec<String>, items: &[String]) {
    for item in items {
        if !list.contains(item) {
            list.push(item.clone());
        }
    }
}

pub fn get_managed_deny_tools() -> Option<Vec<String>> {
    string_array(get_config().get("managed_deny_tools"))
}

pub fn add_managed_deny_tools(tools: &[String]) {
    let mut all = get_managed_deny_tools().unwrap_or_default();
    push_missing(&mut all, tools);
    set_config_value("managed_deny_tools", Value::from(all));
}

/// Replace the record with exactly `tools` (`[]`: configure owns no deny).
pub fn set_managed_deny_tools(tools: &[String]) {
    set_config_value("managed_deny_tools", Value::from(tools.to_vec()));
}

pub fn clear_managed_deny_tools() {
    remove_config_value("managed_deny_tools");
}

// Whether configure-mcp wrote OpenCode's `permission.websearch: "deny"`:
// true when it did, false for a fresh --keep-builtin-tools setup (a deny is
// the user's), none for setups from before the record (reset removes it).

pub fn get_opencode_deny_managed() -> Option<bool> {
    get_config()["opencode_deny_managed"].as_bool()
}

pub fn set_opencode_deny_managed(managed: bool) {
    set_config_value("opencode_deny_managed", Value::Bool(managed));
}

pub fn clear_opencode_deny_managed() {
    remove_config_value("opencode_deny_managed");
}

// Allow entries configure-mcp removed from Claude Code settings files (the
// user-level ones and other projects' .claude/settings.local.json), so reset
// can put them back: `managed_allow_removals: [{"path": ..., "tools": [...]}]`.

/// Each settings file with the allow entries configure-mcp removed from it.
pub fn get_managed_allow_removals() -> Vec<(PathBuf, Vec<String>)> {
    allow_removals_of(get_config().get("managed_allow_removals"))
}

/// The `managed_allow_removals` value, parsed.
fn allow_removals_of(record: Option<&Value>) -> Vec<(PathBuf, Vec<String>)> {
    record
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|e| {
                    let path = PathBuf::from(e["path"].as_str()?);
                    let tools = string_array(e.get("tools"))?;
                    (!tools.is_empty()).then_some((path, tools))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn store_allow_removals(map: &mut serde_json::Map<String, Value>, all: &[(PathBuf, Vec<String>)]) {
    if all.is_empty() {
        map.remove("managed_allow_removals");
        return;
    }
    let list: Vec<Value> = all
        .iter()
        .map(
            |(path, tools)| serde_json::json!({"path": path.display().to_string(), "tools": tools}),
        )
        .collect();
    map.insert("managed_allow_removals".into(), Value::from(list));
}

/// Record that `tools` were removed from the allow list of `path`.
pub fn add_managed_allow_removal(path: &Path, tools: &[String]) {
    if tools.is_empty() {
        return;
    }
    update_config(|map| {
        let mut all = allow_removals_of(map.get("managed_allow_removals"));
        match all.iter_mut().find(|(p, _)| p == path) {
            Some((_, have)) => push_missing(have, tools),
            None => all.push((path.to_path_buf(), tools.to_vec())),
        }
        store_allow_removals(map, &all);
    });
}

/// Forget the record for `path` (restored, or no longer restorable).
pub fn remove_managed_allow_removal(path: &Path) {
    update_config(|map| {
        let mut all = allow_removals_of(map.get("managed_allow_removals"));
        all.retain(|(p, _)| p != path);
        store_allow_removals(map, &all);
    });
}

// Skill folders `keenable setup skills` wrote: `managed_skills: [{"dir",
// "real", "files"}]`. `dir` is the folder as planned, `real` the same folder
// with every link resolved at install time (removal refuses to act when it
// resolves elsewhere now), `files` the relative paths it wrote there, and
// `hashes` the hash of each as written.

/// One `managed_skills` entry, as stored (unvalidated: `setup` checks it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillRecord {
    pub dir: PathBuf,
    pub real: Option<PathBuf>,
    pub files: Vec<String>,
    /// `content_hash` of each file as written, by its path in `files`, to
    /// tell a user's edit from an older version's text. A record made before
    /// 0.16.0 has none.
    pub hashes: BTreeMap<String, String>,
}

/// The `managed_skills` records. A config that can't be read or parsed is
/// an error, not "nothing installed": removal must never report success
/// for skills it can't see. An entry that isn't an object with a string
/// `dir` and a string-array `files` comes back with `dir` empty, so the
/// caller refuses it rather than skipping it silently.
pub fn managed_skills_checked() -> Result<Vec<SkillRecord>, (PathBuf, String)> {
    let config = read_config_checked()?;
    match config.get("managed_skills") {
        Some(v) if !v.is_array() => Err((
            config_file(),
            "its managed_skills is not a list".to_string(),
        )),
        v => Ok(skill_records_of(v)),
    }
}

fn skill_records_of(record: Option<&Value>) -> Vec<SkillRecord> {
    let Some(arr) = record.and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .map(|e| {
            let files = e.get("files").and_then(Value::as_array);
            let all_strings = files.is_some_and(|f| f.iter().all(Value::is_string));
            match (e["dir"].as_str(), all_strings) {
                (Some(dir), true) => SkillRecord {
                    dir: PathBuf::from(dir),
                    real: e["real"].as_str().map(PathBuf::from),
                    files: string_array(e.get("files")).unwrap_or_default(),
                    hashes: e["hashes"]
                        .as_object()
                        .into_iter()
                        .flatten()
                        .filter_map(|(f, h)| Some((f.clone(), h.as_str()?.to_string())))
                        .collect(),
                },
                _ => SkillRecord {
                    dir: PathBuf::new(),
                    real: None,
                    files: Vec::new(),
                    hashes: BTreeMap::new(),
                },
            }
        })
        .collect()
}

/// Replace the record for `record.dir` (`files` empty: forget it).
pub fn set_skill_record(record: &SkillRecord) {
    update_config(|map| {
        // Never replace a value that isn't a list (callers check first with
        // managed_skills_checked, which refuses it).
        if map.get("managed_skills").is_some_and(|v| !v.is_array()) {
            return;
        }
        let mut all = skill_records_of(map.get("managed_skills"));
        all.retain(|r| r.dir != record.dir);
        if !record.files.is_empty() {
            all.push(record.clone());
        }
        if all.is_empty() {
            map.remove("managed_skills");
            return;
        }
        let list: Vec<Value> = all
            .iter()
            .map(|r| {
                let mut e = serde_json::json!({"dir": r.dir.display().to_string()});
                if let Some(real) = &r.real {
                    e["real"] = Value::from(real.display().to_string());
                }
                e["files"] = Value::from(r.files.clone());
                let hashes: serde_json::Map<String, Value> = r
                    .hashes
                    .iter()
                    .filter(|(f, _)| r.files.contains(f))
                    .map(|(f, h)| (f.clone(), Value::from(h.as_str())))
                    .collect();
                if !hashes.is_empty() {
                    e["hashes"] = Value::Object(hashes);
                }
                e
            })
            .collect();
        map.insert("managed_skills".into(), Value::from(list));
    });
}

/// Create the folder for the skill files one `setup skills` run is about to
/// overwrite: `skill-backups/<Unix time>`, with a suffix when it exists. A
/// `skill-backups` that is a link is refused, so the copies stay private.
pub fn create_skill_backup_dir() -> std::io::Result<PathBuf> {
    let root = ensure_private_config_dir()?.join("skill-backups");
    match fs::create_dir(&root) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    if !root.symlink_metadata()?.is_dir() {
        return Err(std::io::Error::other(format!(
            "{} is a link or not a folder",
            keenable_file_shown("skill-backups")
        )));
    }
    let now = crate::update::now_epoch();
    for n in 1..1000 {
        let dir = root.join(if n == 1 {
            now.to_string()
        } else {
            format!("{now}-{n}")
        });
        match fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e),
            Err(_) => {}
        }
    }
    Err(std::io::Error::other("no free name for a backup folder"))
}

/// An exclusive lock on `setup.lock`, held while `setup skills` re-checks
/// its plan and applies it, so two runs never interleave. None when the
/// lock can't be taken (the caller refuses to go ahead).
pub fn lock_setup() -> Option<fs::File> {
    ensure_private_config_dir().ok()?;
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(config_dir().join("setup.lock"))
        .ok()?;
    file.lock().ok()?;
    Some(file)
}

// Clients configured with `configure-mcp --keep-builtin-tools`, by flag:
// their built-in search tools staying on is a choice, not an issue.

pub fn keeps_builtin_tools(flag: &str) -> bool {
    string_array(get_config().get("keep_builtin_tools"))
        .is_some_and(|flags| flags.iter().any(|f| f == flag))
}

/// Remember (or forget) that `flag`'s client keeps its built-in tools.
pub fn set_keeps_builtin_tools(flag: &str, keep: bool) {
    // No write (and no lock) when nothing changes, the common case.
    if keeps_builtin_tools(flag) == keep {
        return;
    }
    update_config(|map| {
        let mut flags = string_array(map.get("keep_builtin_tools")).unwrap_or_default();
        flags.retain(|f| f != flag);
        if keep {
            flags.push(flag.to_string());
        }
        if flags.is_empty() {
            map.remove("keep_builtin_tools");
        } else {
            map.insert("keep_builtin_tools".into(), Value::from(flags));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::constants::DEFAULT_API_BASE_URL;
    use serde_json::json;

    #[test]
    fn key_without_a_saved_base_belongs_to_production() {
        let config = json!({"api_key": " keen_x \n"});
        assert_eq!(
            stored_key_for(&config, DEFAULT_API_BASE_URL),
            StoredKey::Usable("keen_x".into())
        );
        assert_eq!(
            stored_key_for(&config, "https://evil.example"),
            StoredKey::OtherBase {
                saved_for: DEFAULT_API_BASE_URL.into()
            }
        );
    }

    #[test]
    fn keys_for_an_override_and_production_live_side_by_side() {
        let config = json!({
            "api_key": "keen_prod",
            "api_keys": {"http://localhost:8080/": "keen_local"}
        });
        assert_eq!(
            stored_key_for(&config, "http://localhost:8080"),
            StoredKey::Usable("keen_local".into())
        );
        assert_eq!(
            stored_key_for(&config, DEFAULT_API_BASE_URL),
            StoredKey::Usable("keen_prod".into())
        );
        assert_eq!(
            stored_key_for(&config, "https://gw.example"),
            StoredKey::OtherBase {
                saved_for: DEFAULT_API_BASE_URL.into()
            }
        );
    }

    #[test]
    fn a_key_only_for_an_override_leaves_production_anonymous() {
        let config = json!({"api_keys": {"http://localhost:8080": "keen_local"}});
        assert_eq!(
            stored_key_for(&config, DEFAULT_API_BASE_URL),
            StoredKey::None
        );
        assert_eq!(
            stored_key_for(&config, "https://gw.example"),
            StoredKey::None
        );
    }

    #[test]
    fn the_same_base_spelled_differently_still_matches() {
        let config = json!({"api_key": "keen_x"});
        for base in [
            "HTTPS://API.keenable.ai",
            "https://api.keenable.ai:443",
            "https://api.keenable.ai/",
        ] {
            assert_eq!(
                stored_key_for(&config, base),
                StoredKey::Usable("keen_x".into()),
                "{base}"
            );
        }
        for base in [
            "https://api.keenable.ai:8443",
            "http://api.keenable.ai",
            "https://api.keenable.ai/gw",
        ] {
            assert!(
                matches!(stored_key_for(&config, base), StoredKey::OtherBase { .. }),
                "{base}"
            );
        }
    }

    #[test]
    fn no_key_is_none_whatever_the_base() {
        for config in [json!({}), json!({"api_key": "  "}), json!({"api_key": 7})] {
            assert_eq!(
                stored_key_for(&config, DEFAULT_API_BASE_URL),
                StoredKey::None
            );
        }
    }

    #[test]
    fn unparseable_config_is_refused_for_writes() {
        assert_eq!(parse_config_for_write(None), Ok(json!({})));
        assert_eq!(parse_config_for_write(Some("  \n")), Ok(json!({})));
        assert_eq!(
            parse_config_for_write(Some(r#"{"api_key":"k"}"#)),
            Ok(json!({"api_key": "k"}))
        );
        assert!(parse_config_for_write(Some(r#"{"api_key":"k""#)).is_err());
        assert!(parse_config_for_write(Some("[]")).is_err());
    }

    #[cfg(unix)]
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kn-config-{name}-{}", std::process::id()));
        fs::remove_dir_all(&dir).ok();
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(unix)]
    #[test]
    fn writing_a_symlinked_file_updates_the_target_and_keeps_the_link() {
        let dir = scratch("symlink");
        let real = dir.join("real.json");
        let link = dir.join("link.json");
        fs::write(&real, "old").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();

        atomic_write(&link, "new", false).unwrap();

        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read_to_string(&real).unwrap(), "new");
        fs::remove_dir_all(&dir).ok();
    }

    #[cfg(unix)]
    #[test]
    fn a_planted_temp_symlink_is_not_written_through() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("tmp-link");
        let victim = dir.join("victim");
        fs::write(&victim, "untouched").unwrap();
        let path = dir.join("config.json");
        let tmp = dir.join(format!("config.json.{}.tmp", std::process::id()));
        std::os::unix::fs::symlink(&victim, &tmp).unwrap();

        atomic_write(&path, "secret", true).unwrap();

        assert_eq!(fs::read_to_string(&victim).unwrap(), "untouched");
        assert_eq!(fs::read_to_string(&path).unwrap(), "secret");
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_blank_key_is_never_saved() {
        // Returns before reading or writing any file.
        for blank in ["", " ", "\t\n", "  \r\n "] {
            assert!(!set_api_key(blank), "{blank:?}");
        }
    }

    #[test]
    fn bases_with_keys_lists_every_other_base_production_first() {
        let config = json!({
            "api_key": "keen_prod",
            "api_keys": {
                "https://staging.example": "keen_staging",
                "http://127.0.0.1:9": "  ",
                "https://other.example/": "keen_other"
            }
        });
        assert_eq!(
            bases_with_keys_other_than(&config, "https://api.keenable.ai"),
            ["https://staging.example", "https://other.example/"]
        );
        assert_eq!(
            bases_with_keys_other_than(&config, "https://staging.example/"),
            ["https://api.keenable.ai", "https://other.example/"]
        );
        // An invalid base is left out: its text is never echoed.
        let bad = json!({"api_keys": {
            "https://user:secret@staging.example": "keen_x",
            "http://not-loopback.example": "keen_x",
            "https://ok.example": "keen_x"
        }});
        assert_eq!(
            bases_with_keys_other_than(&bad, "https://api.keenable.ai"),
            ["https://ok.example"]
        );
        // A blank key does not count.
        assert_eq!(
            bases_with_keys_other_than(&config, "http://127.0.0.1:9"),
            [
                "https://api.keenable.ai",
                "https://staging.example",
                "https://other.example/"
            ]
        );
        assert!(bases_with_keys_other_than(&json!({}), "https://api.keenable.ai").is_empty());
    }
}
