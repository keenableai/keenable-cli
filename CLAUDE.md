# Keenable CLI

Rust CLI for Keenable: web search, page fetch and monitors for AI agents, from the terminal or over MCP.

## Build

```bash
cargo build --release
```

## Tests

End-to-end suite in `tests/e2e/` (pytest, run with UV) exercises the real binary against the live API: every subcommand/flag/error path, the stored-login + daemon path (`login --api-key` → commands without the flag → `logout`), `configure-mcp`/`reset` against fake client configs (entry shapes per IDE, dedup, Claude Code deny-list, TOML for Codex, reset round-trips — local file work, no API), installer download + smoke test, semantic-relevance checks (gold facts, authority domains, `site:` parity), and wall-clock latency checks.

```bash
export KEENABLE_API_KEY=keen_...                 # required
export KEENABLE_BIN=./target/release/keenable    # default: `keenable` on PATH
uv run --project tests/e2e pytest tests/e2e -v
```

Markers: `-m "not latency"` / `-m "not semantic"` / `-m "not install"` to skip the slow/live-index/download groups. Requires the `KEENABLE_API_KEY` repo secret in CI.

`offline` marks e2e tests that need no key and no network (`configure-mcp`, `reset`, `config` file work, help/version, `update` without an install receipt). Put it on any new test that never calls the API.

**Coverage:** the `coverage` job in `.github/workflows/ci.yml` runs the Rust tests and `pytest -m offline` against an instrumented debug build with [cargo-llvm-cov](https://github.com/taiki-e/cargo-llvm-cov) and fails when lines covered drop under 80%. The per-file table is in the job summary, `lcov.info` in the `lcov` artifact. Live-API e2e tests are not counted. Locally (a full instrumented build: run it on the devbox):

```bash
source <(cargo llvm-cov show-env --export-prefix)
cargo clean -p keenable-cli && rm -f target/*.profraw
cargo test --all-features && cargo build
KEENABLE_BIN=$PWD/target/debug/keenable uv run --project tests/e2e pytest tests/e2e -m offline
cargo llvm-cov report --summary-only
```

Every PR and push to main also runs the fast part of the suite on Linux (`e2e` job in `.github/workflows/ci.yml`: a debug build, `-m "not semantic and not latency and not install"`, without `test_monitors.py`), so a CLI regression fails its PR instead of the next nightly. Fork and Dependabot PRs get no `KEENABLE_API_KEY` and skip it with a notice; anywhere else a missing key fails the job.

The nightly (`.github/workflows/e2e.yml`, nightly + manual dispatch) always runs a binary with the tests written for it:
- **source legs**: the CLI built from the checked-out commit (`main` on the nightly) with that commit's tests, on **Linux, macOS, and Windows**. The live backend is tested with the newest CLI before it is released.
- **release legs**: the latest patch of each of the last 3 minor releases (`COMPAT_MINORS`), installed via its own installer, with the tests checked out from its own tag, on Linux. The live backend must not break CLIs people already have.
- A manual dispatch with a `version` runs only that release, on all three OSes, with its tag's tests (use it after a release). A dispatch on a branch builds that branch.
- Semantic/latency checks run once, on the primary Linux leg. Legs run one at a time (shared key, rate limit).
- A failed nightly posts to Slack (`SLACK_WEBHOOK_URL`) with the failed legs and what a failed source vs release leg means. `.github/workflows/release-reminder.yml` posts there too when a Release run has waited over an hour for approval in the `release` environment (weekdays 07:00 and 13:00 UTC).
- `test_monitors.py` creates one monitor per run (name prefix `keenable-cli-e2e-`, no schedule, no webhook) and deletes it; leftovers from an interrupted run are deleted before the next create.

Smoke checks (`.github/workflows/smoke.yml`, every 30 minutes + manual dispatch) run `tests/smoke/smoke.py` against what users have: the latest released CLI from its installer, the latest Python SDK from PyPI, and the hosted MCP server (`/mcp` with a key, `/mcp-public` without). Each check is one basic call (search, fetch of example.com, checked against the page body) that must hold across releases; a failed check is retried once, except a keyed fetch (it bills every page). CLI calls run under an empty temp `KEENABLE_HOME` with the key in the environment, never argv; MCP calls never follow a redirect. Slack (`SLACK_WEBHOOK_URL`) gets a message only when the result changes against what Slack last heard (a failed post is sent again next run). Only the shared-IP keyless limits (`public_rate_limit_hourly`, `public_rate_limit_per_second`) pass with a note; every other rate limit fails. Run it locally with `KEENABLE_API_KEY=keen_... uv run --no-project tests/smoke/smoke.py`. Keep it small: a new check belongs here only if it's a basic path users rely on; everything else goes in the e2e suite.

So main's tests describe main's binary: never add a "skip on a binary that predates X" gate for a merged but unreleased feature.

The reverse case, a deliberate, documented backend change that makes a released tag's test wrong, is fixed in main's tests and listed in `RELEASE_DESELECT` in `e2e.yml` (pytest node ids, with the reason), which only release legs deselect. A regression is never listed there: it gets fixed in the backend. Drop an entry once no release under test carries the old test.

The suite isolates each run by pointing `KEENABLE_HOME` at a temp dir (see "Config & path resolution" below). Release legs install via the shell installer on Unix and the PowerShell installer (`keenable-cli-installer.ps1`) on Windows. The Unix-only daemon tests and the shell-installer test self-skip on Windows (`os.name != "posix"`), so the same `pytest tests/e2e` invocation works on every platform.

## Project Structure

```
src/
  main.rs              # CLI entry point, clap definitions
  ui.rs                # Shared terminal UI helpers (header, step_done, success, error, hint, out)
  output.rs            # Output mode of search/fetch/monitors (Yaml | Json | Pretty), print_machine, print_result
  filter.rs            # --fields / --jq: key selection and the jaq filter applied to successful JSON output
  constants.rs         # Default API URL, KEENABLE_API_URL name, OAuth config
  config.rs            # ~/.keenable/ config and credentials read/write
  api.rs               # HTTP client factories (api_key_client, bare_client), ApiError, response handling
  update.rs            # GitHub Releases version check (cached, non-blocking), `update --check` report shaping
  env.rs               # KEENABLE_YES / KEENABLE_NON_INTERACTIVE switch parsing
  daemon.rs            # Background daemon for connection reuse (auth + unauth)
  retry.rs             # --retries / --timeout of search and fetch: Policy, wait_before_retry, retry_notice
  net.rs               # Shared HTTP client builder: trust roots, proxy reporting, error chains + hints, --verbose
  commands/
    login.rs           # Device code login + --api-key direct save; also logout
    config_cmd.rs      # CLI configuration settings
    ide.rs             # Shared IDE definitions and config helpers
    configure_mcp.rs   # Client detection, MCP configuration, interactive setup
    change_log.rs      # ~/.keenable/changes.jsonl: one line per client config file configure-mcp / reset wrote
    reset.rs           # Remove Keenable MCP and restore defaults
    search.rs          # search, fetch commands
    search_batch.rs    # search --batch / --jsonl: one search per query, bounded concurrency, JSON Lines
    status.rs          # status: key source, /v1/auth/user identity, /v1/billing balance (direct)
    stdin_args.rs      # `-` as the search query, among fetch URLs or batch queries: read it from stdin
    doctor.rs          # doctor: local + remote health checks, read-only, {ok, checks} with --json
    setup.rs           # setup: agent skills (embedded from skills/) install/remove/status; setup mcp = configure-mcp
    monitors.rs        # monitors subcommands (/v1/monitors), direct HTTP, never through the daemon
    update_cmd.rs      # Self-update via axoupdater (needs the installer's receipt); `update --check` dry run
    completion.rs      # completion <SHELL>: shell completion scripts via clap_complete
    man.rs             # hidden `man [--dir DIR]`: man pages via clap_mangen
    docs.rs            # `keenable docs [TOPIC] [CODE]`: topic -> docs URL, open or print
    mcp.rs             # `keenable mcp`: stdio MCP server bridged to the hosted MCP server (Streamable HTTP)
skills/                # Agent skills (SKILL.md), the single source: embedded by setup.rs, read by `npx skills add`
  keenable/            # router: which skill, keys, cost, errors (rules/, references/)
  keenable-search/     # keenable search
  keenable-fetch/      # keenable fetch
  keenable-research/   # multi-source research
  keenable-docs-lookup/ # current docs before writing code
.claude-plugin/plugin.json  # lets this repo be a Claude Code plugin source (skills only)
assets/
  login_success.html   # Styled OAuth callback success page
  login_failure.html   # Styled OAuth callback failure page
man/
  man1/*.1             # Generated man pages (keenable man --dir man/man1), shipped in every release archive
action.yml             # Composite GitHub Action: installs the CLI with the release installer (see Packaging)
Dockerfile             # Multi-stage container build (not published); .dockerignore keeps the context small
dist-workspace.toml    # cargo-dist release config: targets, installers, attestations (see Packaging)
```

## Conventions

### Login Modes

- **`keenable login`** — interactive device-code flow. Opens browser, provisions API key, enables MCP configuration via `configure-mcp`.
- **`keenable login --api-key <KEY>`** — for CI, servers, agent machines. Saves API key directly, no browser needed. `--api-key -` reads the key from stdin (keeps it out of argv and shell history), or prompts without echo when stdin is a terminal; help text and docs lead with that form. A blank key (`--api-key ""`, an empty line on stdin, an empty key from the server) is never saved: login exits 1 before any request, and the stored key and the daemon are left alone. `config::set_api_key` refuses a blank key and returns `false`.
- **`keenable login --non-interactive`** / **`keenable login --complete <DEVICE_CODE>`** — the two-step agent login (`login_start` / `login_complete`). Step 1 requests the device code and prints one JSON line on stdout (`handshake_json`: `browser_url` — `verification_uri_complete` when it passes `is_web_link`, else `verification_uri`, else the login fails — `verification_code`, `expires_in`, `interval`, `next_step` = `["keenable","login","--complete",<device_code>,"--interval",<interval>,"--expires-at",<now + expires_in, Unix seconds>]`) and exits 0 without polling or opening a browser. The device code redeems the key once approved, so it appears only in `next_step` on stdout, never on stderr (the hint points at `next_step`). Step 2 polls with the same `poll_for_token` / `classify_poll` (`PollMode::Complete`: first poll at once, every `--interval` seconds until `--expires-at`, defaulting to 5 seconds and 10 minutes when they are absent; each poll's timeout, body included, is the time left (at most 10s), and any wait is capped at `MAX_WAIT_SECS` (a day) so a huge `--expires-at` can't overflow; gives up with exit 7 after 3 polls in a row without a whole HTTP answer (a body cut off counts), and counts every 5xx toward `MAX_SERVER_ERROR_RETRIES`, a gateway page without a JSON error too). `--complete` takes a code that starts with `-` (`allow_hyphen_values`), and `--complete -` reads the code from stdin (`read_key`, out of the process list; a terminal on stdin is an error, never a wait); `--interval` / `--expires-at` require `--complete`. It saves through `config::try_set_api_key` + `daemon::kill_daemon` and prints `complete_json`: `{"ok":true}` plus the token response's `org_id`, `key_id` and `label` when they are non-blank strings (`token_identity`, with any copy of the issued key masked by `status::Scrubber`; never `api_key` / `access_token`, and no email, which the flow never learns). Both run `agent_preflight` first: a home directory, SSL_CERT_FILE, and `config::check_config_writable` (the config parses and a file can be created where the write lands). Failures: one JSON line on stdout (`exit_agent_error`: `ApiError::to_machine_value_with_hint(false, …)`, search's error keys with login's own `hint`, `billing_url` on a keyless 429; through `output::print_machine`) and `ui::error_line` on stderr, a failed save after approval included; `complete_failure` picks `--complete`'s exit and hint: the transport exit (7) with "run the same `--complete` again" for a network error, 9 for a server error that persists (status >= 500 after `MAX_SERVER_ERROR_RETRIES`, by status whatever the body's `type`: the code is still valid), else exit 1 with a hint to get a new code (expired/denied/invalid code, wait ran out, local errors). A refused code request is read with `api::error_response`, like search and fetch, and exits with `ApiError::exit_code` (3/4/5/6/8/9). The agent steps are `Output::Json` in `tool_output`, so an invalid `KEENABLE_API_URL` is the JSON error of `api::exit_invalid_api_base` and no update check runs. The flags conflict with `--api-key` and each other (exit 2). They are never switched on by a missing terminal: plain `keenable login` without a terminal on stdin still blocks, and adds one `sub_hint` pointing at the two-step flow (and at `KEENABLE_NON_INTERACTIVE=1`). Only an explicit truthy `KEENABLE_NON_INTERACTIVE` turns a plain `keenable login` into `--non-interactive` (see Environment switches under Configure MCP Command).
- The device flow uses the server's `verification_uri` only when it is https (or http to loopback), and prints that same link in the hint; any other link stops the login with a hint to use `--api-key -`.
- `login` and `logout` check that `config.json` can be written before doing anything (`config::ensure_config_writable`), so login never provisions a key it can't save; `logout` stops the daemon first, and again after removing the key, so a daemon a concurrent command started with the old key doesn't survive. `logout` warns when client MCP configs still hold a key (`mcp_common::clients_holding_api_key`) and points at `keenable reset --all`.

### Output Format

All tool commands (`search`, `fetch`, `monitors`) output **YAML by default** (token-efficient for agents). With a key, the response's `usage` object passes through to YAML (and JSON), and `-p` shows `balance_line`: `Balance left: $N` from `usage.balance` (Money; its `amount` is an exact decimal string from backend #947 on, a number with `amount_decimal` before, read by `money_amount` and never through f64; a whole-number `amount` alone is read too, a fractional one is ignored, since the response is decoded through f64), else `Credits left: N` from `usage.credits_remaining` (servers before backend #951). From #951, POST /v1/fetch has one call-level `usage` and pages carry none: a single-URL fetch prints the page with the call's `usage` added (`single_page_with_call_usage`), and a batch uses the call-level balance, else the lowest per-page balance (`batch_balance_line`, compared exactly by `cmp_decimal`), else the lowest per-page credits, else call-level credits. A single result that is not an object is a `Failed to parse response` error (exit 1), with or without a key.
Use `--json` for the same value as compact one-line JSON (`serde_json::to_string`, key order kept) and `-p` / `--pretty` for pretty-printed human-readable output; the two conflict (usage error, exit 2). Both flags are declared once, in `OutputArgs` in `main.rs` (flattened into search, fetch and monitors, `global` so `monitors` takes them on either side of its subcommand); `OutputArgs::output` gives the mode and refuses the conflict clap can't see across levels. `tool_output` works the mode out once per run. The mode is `output::Output` (`Yaml | Json | Pretty`, `is_human` / `is_machine`), threaded through every function that picks machine vs human output; never pass a `human: bool`; the management commands have no mode (`None`). Machine output (YAML or JSON) goes through `output::print_machine(&value, output)` (successful answers: `output::print_result`, see below), never `serde_yaml` or `ui::stdout` directly. Everything YAML mode does, JSON mode does too: the same values, errors with the same keys, the same `error: …` / `warning: …` lines on stderr, the same exit codes, and no update check.
`--fields <a,b,...>` (comma-separated, repeatable; `filter::parse_field` rejects an empty name, exit 2) and `--jq <EXPR>` (`filter::parse_jq` compiles it with jaq-core/jaq-std/jaq-json while clap parses, so a bad filter is exit 2 before any request) live in `OutputArgs` next to `-p` / `--json`: both imply `--json` and conflict with `-p` (across levels too, `OutputArgs::output`). `main` records them once with `filter::install`; a successful answer is printed with `output::print_result(&data, output, shape)`, which applies them in JSON mode and is exactly `print_machine` otherwise, so YAML / `--json` output never changes. `Shape::Items(key)` keeps the named keys in each element of that array (search and multi-URL fetch: `results`; monitors list/results/runs/deliveries: `data`, `View::shape`) and leaves the other top-level keys; `Shape::Object` filters the answer itself (a fetched page, a monitor, a run, stats). Keys come out in the order asked and are never added as null; in a multi-URL fetch (`Shape::Pages`) a failed `{url, error}` entry is kept whole, since errors are never filtered (other lists, such as monitor runs, filter items with an `error` key like any other); the missing-field check looks at every item; a field no item has is one `warning: field "x" is not in any result` line (`ui::warning_line`), not printed when there are no items. `--fields` given on both `monitors` and its subcommand: clap's global-flag propagation keeps only the subcommand's, so for `monitors` `main::tool_selection` reads every `--fields` from argv (`fields_in_argv`, in order, up to `--`). `--jq` compiles with jaq's loader and refuses `import` / `include` (`jaq_core::load::import`), so a filter never needs a file; `filter::write_json` refuses keys that print alike (a byte key with invalid UTF-8). `--jq` (`allow_hyphen_values`, so `--jq -1` works) runs after `--fields` and streams each output to stdout as it is produced (`filter::run_jq`; it stops when the reader goes away, `ui::stdout_open`): strings raw (like `jq -r`; through `ui::printable` when stdout is a terminal), the rest as compact JSON via `filter::write_json` (numbers keep jaq's exact digits, big integers too; NaN as `null`, ±Infinity as ±`f64::MAX`, as jq does; a value JSON can't hold, such as a non-string object key, is a runtime error); a runtime error, after the lines before it, prints `error: jq: …` and exits 1. Errors never go through `print_result`: `handle_api_error`, `exit_invalid_api_base` and a multi-URL fetch where every URL failed call `print_machine`, so an error is the plain JSON error object whatever the flags. An answer holding the one-time webhook secret (`monitors create` / `update --webhook`) is filtered like any other, and with `--fields` / `--jq` the secret also goes to stderr (`warning: webhook secret: …`), as with `-p`, so it is never lost.
In pretty mode the **result content** (search results, fetched pages, the `[i/n]` labels of a multi-URL fetch, with a one-line `<url>: failed (<error code or title>)` under the label of a failed URL (the message and hint go to stderr), monitor views) goes to **stdout** through `outln!` (one line, formatted like `eprintln!`; `outln!()` for an empty line) or `ui::out_indented` (a block, such as page content, in one write), so `-p > file` keeps it; the header, warnings, hints (including `Balance left` / `Credits left`), "No results found."-style notes, errors, prompts and the update notice stay on stderr.
A search response's `warnings` list (deprecated request parameters) passes through to YAML (and JSON) as sent, and each entry's `message` (or `code`) also goes to stderr as a one-line `warning: …` (`ui::warning_line`, like `ui::error_line`) so scripts that only watch stderr see it; `-p` prints each with `ui::warning`. The mode comes from `search::pick_mode` (forced_search_mode > `--mode` > default_search_mode, legacy `standard` sent as `realtime`); when a forced mode drops a different `--mode`, a `warning: --mode X ignored: forced_search_mode is Y (…)` line goes to stderr (`ui::warning` with `-p`). `--moderation <moderate|strict>` (`parse_moderation_flag`: case-insensitive, an empty value counts as not given, any other value is exit 2) goes into the body only when given a level; the CLI never sends the deprecated `safety_mode`.
Use `--api-key <KEY>` (or the `KEENABLE_API_KEY` env var; flag wins) to override the stored key for one-off calls. Either override bypasses the daemon and goes direct. A blank `--api-key` value is an error (exit 1, "Empty API key"), never a fallback to the stored key or to anonymous requests; a blank `KEENABLE_API_KEY` prints a warning on stderr and is ignored. `api::api_key_client` sends no `X-API-Key` header for a blank key.
Use the global `-v` / `--verbose` flag to print network details to stderr: the proxy in use and its source, the trusted CA sources, and the full error chain on failure. It also bypasses the daemon (see Daemon).
`-q` / `--quiet` (in `OutputArgs`, `global`, so only search, fetch and monitors have it; `main` calls `ui::set_quiet` once, never for a management command) drops stderr noise in every mode: `ui::header`, `ui::warning`, `ui::warning_line`, `ui::hint`, `ui::info` and `ui::gap` (the blank line between pretty blocks; use it instead of `eprintln!()` outside error paths) print nothing, so the retry notices, the `--fields` missing-field warning, response `warnings` on stderr (they stay in the YAML/JSON), balance lines and "No results found."-style notes go; `main` skips the update check. Never quiet: `ui::error` / `ui::error_line` / `sub_*`, stdout, prompts (and the GET that names a monitor in the delete prompt). Text that must survive `-q` runs inside `ui::loud(|| …)` (a thread-local depth, so the closure must be synchronous): everything `search::report_api_error` and `print_error_hints` print, `ApiError::print_details`' hint, a failed URL's hint in a multi-URL fetch, the `exit_invalid_api_base` hint, the hints of `config::require_home_dir` and `exit_config_error`, the `-v` report (`net::report`), the monitors webhook secret (both the `-p` warning and the `--fields` / `--jq` `warning: webhook secret: …` line) and "Nothing deleted." after a prompt. `tests/quiet_term.rs` and `tests/e2e/test_quiet.py` (offline) cover it against a loopback stub.

```bash
keenable search "query"                        # YAML output (for agents)
keenable search "query" -p                     # Pretty output (for humans)
keenable search "query" --json                 # Compact one-line JSON (for scripts)
keenable search "query" --fields title,url --jq '.results[].url'   # Selected keys, then a jq filter
KEENABLE_API_KEY="$KEY" keenable search "query"  # Use a specific API key (or --api-key)
```

Management commands (`login`, `logout`, `configure-mcp`, `config`) always output human-readable text. `status` is one too (text by default, update check), except that its report goes to stdout (`outln!`; the header, warnings and hints on stderr), and `--json` prints compact JSON on stdout through `output::print_machine` and skips the update check. `docs` prints only a URL on stdout unless it opens a browser (see Docs Command). `doctor` prints its report on stderr (`--json`: compact JSON on stdout through `output::print_machine`) and never runs `main`'s update check (its `cli_version` check is one).

### Status Command (`src/commands/status.rs`)

`keenable status [--json] [--api-key KEY]` reports who the CLI calls the API as, like `gh auth status`.

- **Key resolution** is search's: `search::key_override_or_exit` (`--api-key` wins over `KEENABLE_API_KEY`; a blank flag exits 1, a blank env var warns), then `config::stored_key_in`. `key_source` is `flag`, `env`, `config` or `null`. Without a usable key, every other base with a saved key (`config::bases_with_keys_other_than`, production first) is reported (`authenticated: false`, `key_saved_for` as a list, `other_base_hint`) and no key is sent; exit 0, like keyless (`tier: "keyless"`, no API request).
- **With a key**, `GET /v1/auth/user` and `GET /v1/billing` (`api::get_json_at`, on one `api_key_client`) run concurrently, direct (never the daemon), 10s timeout each. An auth failure goes through `search::handle_api_error` (JSON error on stdout + `error_line` with `--json`; exit 3 for a rejected key, 7 for the network), after `redact` masks any copy of the key in the server's text; `Scrubber` masks it in successful answers too (identity, billing URL), and the billing warning keeps its cause (`print_cause`, the chain with `-v`). A 200 without `org_id` is not a confirmed key: `unconfirmed_key`, exit 1. Without a key override, a config that can't be read or parsed is an error (`config::read_config_checked`, exit 1), not keyless. `key_saved_for` lists only bases `api::is_valid_api_base` accepts, so a hand-edited entry with a password is never echoed. A billing failure alone leaves `balance` and `billing_url` `null` with a stderr warning (`warning_line` with `--json`), exit 0.
- **Keys are masked** (`mask_key`: the `keen_` prefix and the last 4 characters, nothing of a key under 12 characters past the prefix). Never print a full key.
- JSON keys (in order): `authenticated`, `key_source`, `key`, `api_url`, `user {email, display_name}`, `org {id, name}`, `balance {available: <amount_decimal>, currency}`, `billing_url`, `default_search_mode`, `forced_search_mode` (only values search accepts; a forced mode wins over `--mode`, and the text's mode line says so), `cli_version`. The user id is not output.

### Doctor Command (`src/commands/doctor.rs`)

`keenable doctor [--json] [--api-key KEY]` runs health checks and reports each as a `Check {name, status: ok|warn|fail, message, fix?}` (`fix` only when not ok), in this order: `cli_version`, `api_url`, `certificates`, `proxy`, `api_reachable`, `api_key`, `daemon`, `mcp_clients`. Human output: one `ui::success` / `ui::warning` / `ui::error` line per check, `Fix: …` as `ui::sub_info`, a summary line. `--json`: `{"ok": bool, "checks": [...]}` on stdout via `output::print_machine`. Exit 1 when any check is `fail` (`exit_code_of`), else 0; warnings never fail it.

- **Read-only.** It writes no config (client configs are read with `mcp_common::client_reports`, the same detection and issue list as `configure-mcp` status mode via `status_issues`), and starts or stops no daemon (`daemon::probe_daemon` only connects and sends the `identity` handshake, under one 2s deadline with a capped answer; unlike `is_daemon_running` it never removes a stale socket; only an object with a boolean `ok` counts as a daemon). The version fix is `update_cmd::install_method`'s command, as `update --check` picks it. The version check is `update::latest_version_readonly`: a fresh cache entry whose last check fetched it (`"fetched": true`; a failed check carries the old version over with `false`), else a quiet GitHub fetch, never written; an unknown latest version warns, it is never reported as up to date. An unresponsive daemon's fix never names the pid-file pid (it may be stale).
- **Never exits early on setup errors.** `main` skips `check_api_base` for doctor: an invalid `KEENABLE_API_URL` is a failed `api_url` check (message from `api::resolved_api_base`, fix `api::invalid_api_base_hint`), and `api_reachable`, `api_key` and `daemon` are warnings "Skipped: KEENABLE_API_URL is invalid". Doctor must not call anything that calls `api::api_base()` on that path (`net::proxy_for` takes the URL). A blank `--api-key` (`search::key_override_checked`) or a `config.json` that can't be read is a failed `api_key` check, not an exit. A bad `SSL_CERT_FILE` is a failed `certificates` check (`api::cert_file_problem`, the non-exiting half of `exit_on_bad_cert_file`); the remote checks then fail on the client build without sending anything.
- **Remote checks** run concurrently with the update check, direct, 10s timeout: `api_reachable` is a keyless `GET /v1/billing` (any 2xx is ok, a 5xx or transport error fails with the cause and hint, a 429 or other 4xx warns); `api_key` resolves the key exactly like `status` (`status::resolve_key`, then `status::fetch_user`, which masks the key in the answer and errors and refuses a 200 without `org_id`; `mask_key`, `logged_in_line`) and calls `GET /v1/auth/user` only with a key for this base: no key warns (free tier, fix `keenable login`), keys saved only for other bases warn with `status::other_base_hint` and are never sent, a rejected key (exit code 3 class) fails, anything else warns. The `proxy` check is scheme-aware (`net::proxy_for`, `net::unusable_proxy_vars(url, …)`: `HTTP_PROXY` for an http loopback base; only the first present name of each pair, as the lookup reads it).
- `mcp_clients` warns when a detected client is not configured or has issues (fix: `configure-mcp --<flag>`, or `--all` for several) and carries `clients: [{name, flag, configured, issues}]`. It checks entries against the production key (`config::api_key_for(DEFAULT_API_BASE_URL)`), as `configure-mcp` writes it. A client whose config can't be parsed (`ClientReport::unreadable`, not in JSON) makes the fix "Fix or remove <path>, then run …", since `configure-mcp` refuses to rewrite it; `ide::read_config` never quotes the file in its error (a TOML error gives the line and message only). Human output passes client issues through `ui::one_line` (they quote entry names).

### Monitors Command (`src/commands/monitors.rs`)

`keenable monitors <create|list|get|update|pause|resume|delete|trigger|runs|run|results|deliveries|stats>` calls the Monitors API at `/v1/monitors` (backend-ts forwards it to keenable-monitors). Like search/fetch: YAML on stdout by default, `--json` for compact JSON, `-p` for a readable view (the monitors, results, runs or deliveries on stdout; the header, "nothing yet" notes, the webhook-secret warning and the `--cursor` hint on stderr), `--api-key` / `KEENABLE_API_KEY` override, the same `handle_api_error` output and exit codes. Unlike them:

- **A key is required.** There is no public endpoint: without a key (or with only another base's stored key) the command stops before any request with an `authentication_error` (exit 3) and a `keenable login` hint.
- **Never through the daemon.** The daemon's failure path retries a request directly, which `execute` allows because search and fetch are reads; a create, update or delete sent twice would act twice. Monitor calls are rare, so connection reuse buys nothing.
- **Flags map to the v1 body** in `monitor_body`: `--every` / `--cron` (+ `--timezone`) / `--once` are `schedule`, `--no-schedule` and `--no-webhook` send `null`, `update` sends only the flags given. Ids are percent-encoded so they stay one path segment.
- **`delete` confirms** with a prompt that names the monitor (`monitor_label`: a best-effort read-only GET before asking; the id alone when it fails; `--yes` skips the GET). Without a terminal on stdin and stderr, or when the prompt fails, it refuses (exit 1, `code: confirmation_required`) unless `--yes` is on the command line. `KEENABLE_YES` deliberately does not apply (#180): a variable set once for CI or `configure-mcp` must never approve an irreversible delete. The refusal's hint tells an agent to confirm with the user before rerunning with `--yes` (or to pause instead), never to just pass it. Only an answered "no" exits 0.
- **`update` with no flags** is a usage error (exit 2), not an empty PATCH.
- `results` is the API's `/v1/monitors/{id}/results`: what a search monitor finds is a result. "Page" only means a watched URL (a page monitor, or a page attached to a search monitor).
- Output passes the API's fields through as sent; the CLI never adds fields the v1 API dropped.

### Agent Skills (`skills/`, `src/commands/setup.rs`)

`skills/` is the one source of the CLI-backed skills (`keenable` router, `keenable-search`, `keenable-fetch`, `keenable-research`, `keenable-docs-lookup`). Other Keenable repos and app.keenable.ai/SKILL.md should copy or link it, never keep their own edited copy; MCP-backed skills keep other names, and no two Keenable skills share a name.

- **Embedded.** `SKILL_FILES` in `setup.rs` `include_str!`s every file; `every_file_under_skills_is_embedded` fails when `skills/` and the list differ. Add a file in both places.
- **Checked against this build.** `every_command_in_the_skills_parses` runs every `keenable …` line of every ```bash block through `Cli::try_parse_from`, so a renamed or removed flag fails `cargo test`. Put runnable commands in ```bash blocks and syntax summaries in ```text blocks. `skill_frontmatter_follows_the_spec_and_stays_factual`: `name` = folder, ≤ 64, lowercase-hyphen; `description` ≤ 1024, third person ("Searches …"), says "Use …", no priority words (`BANNED`: best, fastest, always, recommended, instead of …); `allowed-tools` only from `ALLOWED_TOOLS` (read-only: `keenable search *`, `fetch *`, `status`, `doctor`, `--version`; never a blanket `Bash(keenable *)`, which would pre-approve configure-mcp, reset or `monitors delete --yes`); body under 500 lines. Descriptions state facts and triggers; they never name or put down other tools. Links must resolve inside the skill; skills named in the text must exist.
- **No version pins** in skills: they say to run `keenable <command> --help` when a flag is rejected.
- **`keenable setup skills`** (`--agent`, `--project`, `--dry-run`, `--yes`, `--remove`, `--force`): `SkillAgent` holds each agent's detect folder, user-level and project skills folder (the paths `npx skills add` uses; several agents share `.agents/skills`, one target; `CLAUDE_CONFIG_DIR` and `XDG_CONFIG_HOME` move Claude Code's and OpenCode/Devin's folders unless `KEENABLE_HOME` is set, and a relative home is made absolute). Without `--agent`, agents whose folder exists. It prints the plan, then asks (`confirm`: `--yes`, else `KEENABLE_YES`, else a prompt, else exit 1 with the "confirm with the user" hint). Installing into Claude Code from inside Claude Code (`mcp_common::inside_claude_code`) ignores `KEENABLE_YES`: the skills' `allowed-tools` pre-approves `keenable search` / `fetch`, so it is a permission change (`reaches_claude_code` also counts a target that resolves to `~/.claude/skills` or ends in `.claude/skills`). Each skill folder: `State` Missing / UpToDate / Outdated (recorded, differs or has stale files) / Foreign (not recorded, or a link; left alone unless `--force`) / Conflict (a link or non-plain file inside, or a recorded folder whose real path differs from the record's `real`; `--force` replaces links only in a folder that isn't recorded). Nothing is written or deleted through a link (`link_inside`, `make_parents`, `remove_link`); comparisons read at most the expected length + 1 from plain files only (`file_matches`). Records (`config::SkillRecord {dir, real, files}`, read with `managed_skills_checked`, so a config that can't be read is exit 1, never "nothing installed") are used whole or not at all (`record_problem`: absolute `keenable*` folder, `real` set, plain relative files). Ownership is per file, recorded only after each write, so a failure never hands `--remove` a file it didn't write; changes are logged even when a later step fails. After the prompt, `setup.lock` is taken and the plan recomputed (each entry carries the resolved folder, and `--remove` the per-file delete/skip list); a different plan exits 1 with nothing changed. The prompt needs a terminal on stdin and stderr, and a prompt error is exit 1, not a cancel. A record whose `managed_skills` is not a list is an error. Install refuses a folder path that isn't UTF-8 (the record couldn't round-trip it). A partial `--remove` keeps only the files that failed in the record. `--remove` (all records, or those under the `--agent` / `--project` folders) deletes only recorded plain files, skips links, prunes empty folders, keeps files it didn't write, forgets a folder that became a link or resolves elsewhere without touching it, and keeps the record on a failure for a retry. Up-to-date skills are never rewritten.
- **`keenable setup`** (no subcommand) and `--dry-run` skip `main`'s update check (they write nothing). `keenable setup` is read-only status for detected agents at user level, plus project folders it installed into. **`setup mcp`** takes `ConfigureMcpArgs`, the same struct as `configure-mcp`, and runs the same code.
- `tests/e2e/test_setup_skills.py` (offline) covers install, idempotence, dry run, refusal without a terminal, the Claude Code gate, project scope, foreign folders, `--force`, `--remove` and `setup mcp`.

### Fetch Command (`src/commands/search.rs`)

- Inputs that are wrong on their face never reach the API: clap rejects an empty (after trimming) search query (`search::parse_query`), `main::check_fetch_urls` rejects a fetch argument that is not an absolute `http`/`https` URL (`search::check_fetch_url`, `-` excepted; not a clap value parser, since clap would echo the raw value and any password in it), both before the `KEENABLE_API_URL` check, and `stdin_args::urls_from_reader` applies the same check to each stdin URL (after the `KEENABLE_API_URL` check, before any request). All exit 2; messages show credentials as `***@`. Only this much is checked locally; everything else about a URL, and range checks like `--max-results`, stay with the server.

`keenable fetch <URL>...` takes 1 to 20 URLs (clap caps the count; duplicates are left to the server; the same without a key).

- **With a key** (override or stored, any base): one `POST /v1/fetch`. `FetchOptions::post_body` maps `--max-chars`, `--prompt`, `--schema`, `--links`, `--images` into `content` and `--max-age-hours` into `retrieval`; `--session-id` goes in the `X-Keenable-Session-Id` header, since the body rejects unknown fields. One URL prints `results[0]` as a page (a failed page goes through `handle_api_error` as that URL's error); several print the whole `results` list. Exit non-zero only when the call fails or every URL failed, with `dominant_exit_code` of the page errors.
- **Without a key**: one keyless `POST /v1/fetch/public` of up to `MAX_FETCH_URLS` (20) URLs, the same limit as a keyed call (backend-ts: the call counts once toward the keyless per-second limit, each URL toward the hourly one) (body `urls`, plus `content.max_chars`, `content.prompt` and `retrieval.max_age_hours` when set). Its answer is printed exactly like the keyed one (one URL: `results[0]` as a page; several: the `results` list), with `authenticated` false for hints; an empty `results` is `Failed to parse response`. It takes every option a keyed call does (`FetchOptions::post_body` builds the same body for both; the API documents that `/v1/fetch/public` takes the same body).
- **`--jsonl`** (conflicts with `-p`, forces JSON mode in `tool_output`): with several URLs, one line per `results` entry instead of the object: a page through `output::print_result_line` (`Shape::Object`, `--fields` / `--jq` applied, missing-field warnings once over the whole list via `output::warn_missing_fields` with `Shape::Pages`), a failed `{url, error}` entry whole through `print_machine`. The call's other top-level keys (`usage`) are not printed. One URL is the same as `--json`. Exit codes as without it.
- **`-` reads stdin** (`src/commands/stdin_args.rs`, run by `main::read_stdin_args` after clap parsing and the `KEENABLE_API_URL` check, before any request; what argv alone shows, the URL count and `-` twice, is checked earlier by `main::check_fetch_urls`, before the API URL): `keenable fetch -` replaces a single `-` among the URLs, in its position, by stdin's URLs (one per line, trimmed, blank lines and lines starting with `#` skipped); the total after expansion must be 1 to `MAX_FETCH_URLS` (checked there, not by clap, so `-` takes no slot), and stdin is read up to `MAX_STDIN_BYTES` (1 MiB), with a leading byte-order mark skipped; URLs are read a line at a time (`urls_from_reader`), so the first URL over the limit stops the read at once, even when the writer never ends. `keenable search -` makes all of stdin the query (lines trimmed, blank ones dropped, joined with single spaces); a literal `-` query can only come through stdin (`echo - | keenable search -`). Empty input, `-` twice, too many URLs, unreadable stdin, or `-` with a terminal on stdin (it never waits for typing) is a clap-style usage error (exit 2, `main::exit_usage_error`). The 20-URL limit applies to the expanded list, with or without a key. Without `--batch`, a `search -` whose stdin held several non-blank lines still joins them (unchanged), and `main::read_stdin_args` prints one `warning: N lines on stdin were joined into one query; use --batch to run one search per line` (`resolve_query` returns the line count; `ui::warning` with `-p`).
- `--live` is a hidden, deprecated alias of `--max-age-hours 0` (removed in 0.6.1, restored for 0.6.0 scripts): `main::apply_live_alias` maps it right after parsing and prints `warning: --live is deprecated; use --max-age-hours 0`; with `--max-age-hours` too it is a usage error (exit 2), before the `KEENABLE_API_URL` check and before stdin is read.
- `DaemonRequest::fetch_request` builds the call for the daemon and the direct path: always a POST of `body`, to `/v1/fetch/public` without a key. A keyless transport error is resent (free); a keyed one never is (`bills_every_page`).

### Batch Search (`src/commands/search_batch.rs`)

`search` takes `QUERY...`; more than one without `--batch` is a usage error (`main::check_search_queries`: exit 2, "unexpected argument", tip naming `--batch`), so `keenable search a b` is still refused. `--batch` runs one search per query; `--jsonl` (conflicts with `-p`) without `--batch` runs the one query through the same path. Both make the machine mode JSON (`tool_output`); YAML has no line-per-record form, and JSON Lines lets a reader take each query's result as soon as it is printed, so a batch never prints YAML (there is no flag to ask for it). `-p --batch` is allowed.

- **Queries**: `check_search_queries` checks argv first (`stdin_args::check_queries`: `-` at most once, at most `MAX_BATCH_QUERIES` = 100 besides it); `read_stdin_args` replaces a `-` in its position with stdin's queries (`resolve_queries` / `queries_from_reader`: one per line, trimmed, blank and `#` lines skipped, BOM skipped, read a line at a time and stopped at the first query over 100, `MAX_STDIN_BYTES`); the total must be 1 to 100. All usage errors, exit 2, before any request. A `#` query from argv is kept.
- **Requests**: one `tokio::spawn` per query, gated by a fair `Semaphore` of `MAX_IN_FLIGHT` = 4 (the API limit is per second; the hosted MCP server asks for at most 5 calls at once), each through `search::execute_retrying` with a label (`"<query>": ` before each retry notice). The mode is resolved once (one forced-mode warning). `warm_up_daemon` starts the daemon once beforehand, only when `execute` would use it, so the tasks don't race to start one each.
- **Output**: results are awaited in input order and each printed as soon as it and every one before it are in. Success: `{"query": <as sent>, ...response}` (a `query` the response echoes is replaced) through `output::print_result_line` (`Shape::Items("results")`: `--fields` / `--jq` per line; missing-field warnings once, over every line's results, via `warn_missing_fields`); response warnings go to stderr as `warning: "<query>": …`. Failure: `{"query", "error": ApiError::to_machine_value(authenticated)}` through `print_machine` (never filtered), plus `error: "<query>": <summary_line>` on stderr. `-p`: header `keenable search --batch (N queries)`, then per query an `[i/n] "query"` label on stdout and `search::print_search_results`, or `failed (<code or title>)` on stdout with the error and hints on stderr; the lowest balance at the end (`batch_balance_line`).
- **Exit**: 0 when any query succeeded; when every query failed, `dominant_exit_code` of the errors (as a multi-URL fetch), with `error: all N queries failed` or `All N queries failed.` with `-p` (more than one query).
- **A closed reader stops the run**: once a write to stdout finds the reader gone (`| head -1`; `ui::stdout_closed`, set by `ui::stdout_open`), the queries not yet awaited are aborted, so no more billed searches are sent for output nobody reads; the exit code comes from the queries that ran.
- `tests/batch.rs` covers batch, `--jsonl`, the joined-stdin warning, `fetch --jsonl` and keyless multi-URL fetch against a loopback stub that answers from each request body.

### Retries and Timeouts (`src/retry.rs`)

`search` and `fetch` take `--timeout SECS` (1 to `MAX_TIMEOUT_SECS` = 300, default 60: the HTTP timeout of one attempt) and `--retries N` (0 to 10, default 2), declared once in `RequestArgs` in `main.rs` and installed with `retry::install`. The timeout travels in `DaemonRequest::timeout_secs` (`DaemonRequest::timeout()`), so the daemon and the direct path use the same one; the client waits for the daemon's answer `timeout + 15s`. `search::execute_retrying` wraps `execute`: after a failure, `retry::wait_before_retry` decides: a Keenable 429 waits for its `Retry-After` up to `MAX_RETRY_WAIT_SECS` (30s; a longer one is not retried, its error shows the retry time), or the backoff when none was sent; a server error (exit 9 class) and a transport error back off 1s, 2s, 4s, 8s (+ up to 250ms jitter). Never retried: a timeout (it would multiply a long wait), a refused redirect or certificate error (`fails_every_time`), any other 4xx, local errors, and anything but a 429 on a keyed fetch (`bills_every_page`). Each retry prints `retry::retry_notice` as `warning: …` on stderr (`ui::warning` with `-p`). An error response whose body names no `error` is `Request failed (HTTP <status> <reason>)` (`api::status_error`). `tests/retries.rs` covers it against a scripted loopback stub.

### MCP Stdio Bridge (`src/commands/mcp.rs`)

`keenable mcp [--api-key KEY]` is a stdio MCP server for clients that only start local servers (the alternative to `npx @keenable/mcp`). It reads newline-delimited JSON-RPC on stdin and POSTs each message to the hosted MCP server at `api::api_url("/mcp")` with a key (`X-API-Key`, the header `configure-mcp` writes) or `/mcp-public` without, so `KEENABLE_API_URL` applies like everywhere else (`check_api_base` covers it). The key is resolved like search's (`search::key_override_checked`, then `config::stored_key`; another base's stored key is an error, never sent). Never through the daemon, no update check.

- **stdout carries only JSON-RPC**, one message per line, through one writer task (`write_lines`), so concurrent answers never interleave. Setup errors (a blank `--api-key`, `StoredKey::OtherBase`, a bad `SSL_CERT_FILE`) go to stderr with exit 1 before stdin is read; per-request diagnostics go to stderr only with `-v`. A terminal on stdin gets one hint on stderr and the command keeps waiting for lines.
- **Requests:** `Content-Type: application/json`, `Accept: application/json, text/event-stream`. `initialize` is answered before the next line is read; the `Mcp-Session-Id` of its answer (visible ASCII only) and the `protocolVersion` of its result are sent as `Mcp-Session-Id` / `MCP-Protocol-Version` on every later request. Other messages run concurrently (at most `MAX_IN_FLIGHT`). A stdin line over `MAX_MESSAGE_BYTES` is skipped with a `-32600` error, a line that isn't JSON gets `-32700` (id null), blank lines are ignored.
- **Answers:** `application/json` is written as is; a `text/event-stream` answer writes each event's `data` (events without `event:` or with `event: message`), and reading stops once every request id in the message is answered, so a stream left open never hangs. A 202 or empty body writes nothing; a request still unanswered after the body gets a `-32000` error. A non-2xx whose body is a JSON-RPC response passes through (a null `id` takes the request's); any other error body, and a transport error, becomes a `-32000` error per request id with `error.data` = `ApiError::to_machine_value` (plus `http_status` for an HTTP error). Notifications never get an answer on stdout.
- **EOF:** waits for the messages in flight, then sends `DELETE` with the session id (only when the server gave one; 5s, best effort) and exits 0. The hosted server is stateless today (no session id, 405 for anything but POST), so it normally sends no DELETE.
- The client (`api::mcp_client`) has no limit on the whole request (a tool call's stream can run long): 30s to connect, 300s between reads.
- `tests/mcp_bridge.rs` drives the binary over pipes against a loopback stub (initialize with a session id, an SSE `tools/list` left open, a 202 notification, JSON-RPC and flat error bodies, an unreachable server).
- `configure-mcp` still writes the remote URL entries; it does not write a `keenable mcp` stdio entry.

### Update Command (`src/commands/update_cmd.rs`)

`keenable update` installs the latest release through axoupdater; it needs the installer's receipt for this executable (`installer_receipt`) and refuses Homebrew installs. `keenable update --check` is a dry run that never installs or changes anything:

- It fetches the latest release from the GitHub API (`update::fetch_latest_release`, bypassing the hourly cache, then refreshes the cache with `update::record_latest_version` so the next update notice doesn't fetch again; a failed fetch leaves the cache alone).
- It reports `current`, `latest`, `update_available`, `install_method` and `update_command` (`update::CheckReport`, in that key order). The install method is `homebrew` (`update::is_homebrew_install`, checked first as in `update`), `installer` (the receipt loads and is for this executable; only reads files), else `other`; the command is `keenable update`, `brew update && brew upgrade keenable-cli`, or the installer one-liner.
- Human output on stderr by default, always ending with the update command on a line of its own, never wrapped so it can be copied (after `Run:` / `Update with:`, or, for an `other` install, `Reinstall with:` and a note that the installer installs to `$CARGO_HOME/bin` (`dist-workspace.toml` `install-path`), so a copy elsewhere must be removed or shadowed), whether or not an update exists; `--json` (clap `requires = "check"`, else exit 2) prints the report as one line on stdout via `output::print_machine`.
- Exit 0 whether or not an update exists. When GitHub doesn't give a usable version (transport error, a non-2xx, no `tag_name`, or a tag that isn't a comparable version such as `nightly`: `update::fetch_tag` checks it with `parse_version`), exit 7 with the error and leave the cache alone (`--json`: the error object on stdout plus the `error: …` line on stderr); an unusable `SSL_CERT_FILE` exits 1. The hint says GitHub's rate limit only for a 429 or a 403 with `x-ratelimit-remaining: 0`. The client is `net::client_builder_for(url)`, so `-v` reports the proxy for GitHub and never reads `KEENABLE_API_URL`; the background notification check uses `net::quiet_client_builder`, so it never takes the one `Proxy:` line from the command being run. Versions compare by their numbers, then release over prerelease (`update::parse_version`, as SemVer orders them), so a `0.9.0-rc.1` build sees `0.9.0` as an update. Transport errors come from `ApiError::from_transport_at`, whose hint names `api.github.com` and the proxy for that URL (`net::describe_at`), not the Keenable API.
- `tests/update_check.rs` runs it against a local TLS-intercepting stand-in for `api.github.com` that answers only the exact release request (anything else is a 404); `tests/e2e/test_update.py` runs it against the real GitHub API and skips only on GitHub's rate-limit hint (any other exit 7 fails).

### Completion Command (`src/commands/completion.rs`)

`keenable completion <bash|zsh|fish|powershell|elvish>` prints a completion script generated by `clap_complete` from `Cli::command()` (via `CommandFactory`; use it for anything else generated from the clap definition, such as a man page). The script goes to stdout through `ui::stdout`. It makes no API call, reads no config, runs in `main` before the tokio runtime is built (so it also skips the update check and `check_api_base`), and works without login.

- Most clap_complete generators list hidden subcommands and flags, and clap can't remove either, so `visible_only` rebuilds the whole tree without them (the internal `daemon` and the deprecated `fetch --live` must never be completed); `nothing_hidden_survives_at_any_level` checks it. Building a `Command` from runtime names needs clap's `string` feature.
- clap_complete's PowerShell and elvish scripts (4.6.9) treat every word before the first flag as a subcommand, so `keenable search rust --pre<Tab>` completed nothing. `script` patches their command-path loop to descend only through known subcommands (`patch` matches the generator's exact text and panics on a mismatch, so a clap_complete upgrade that changes it fails the unit tests); `test_completion.py` drives PowerShell's `TabExpansion2` where `pwsh` is installed (the script saved as `.ps1`, the binary on PATH: PowerShell runs a native completer only for a command it resolves). The PowerShell loop stops at the word under the cursor by source offset. Like clap_complete's own bash and zsh scripts, it still takes an option value that equals a subcommand name (`monitors --fields list …`) for that subcommand.
- A new command or flag needs no completion work: the scripts come from the clap definition. `tests/e2e/test_completion.py` checks each script with its shell (`bash -n` plus a real completion, `zsh -n`, `fish --no-execute`, `pwsh`) when that shell is installed, and skips otherwise.

### Man Pages (`src/commands/man.rs`, `man/man1/`)

The hidden `keenable man` prints the top-level page (`keenable.1`, roff from `clap_mangen`, built from `Cli::command()`) on stdout through `ui::stdout`; `keenable man --dir DIR` writes `keenable.1` plus one page per visible subcommand, nested ones included (`keenable-search.1`, `keenable-monitors-create.1`, `keenable-config-set.1`), into DIR. Hidden subcommands (`daemon`, `man`) and clap's generated `help` subcommands get no page. No API call, no config; like `completion`, it runs in `main` before the tokio runtime is built, so no update check.

- **The pages are committed under `man/man1/` and must match the clap definition.** After changing any help text, flag or subcommand, run `cargo run -- man --dir man/man1` and commit the result (delete a page whose subcommand is gone); `committed_man_pages_are_up_to_date` fails with that command otherwise.
- **No version and no date in the pages** (the `.TH` line is ours, the VERSION section is dropped), so the release flow's version bump (`cut-release.yml` only touches `Cargo.toml`, `Cargo.lock` and `CHANGELOG.md`) never makes them stale and the workflow needs no regenerate step. Keep it that way: anything per-build in a page would fail the drift test after a bump.
- `dist-workspace.toml` ships them in every release archive (`include = ["man/"]`, so the archive has `man/man1/*.1` next to the binary and `man -M "$PWD/man" keenable` works). The installer scripts install only the binary; dist's Homebrew formula puts leftover archive files, `man/` included, in `pkgshare`. `.gitattributes` keeps the pages LF on Windows runners.
- `after_help` text is laid out for the terminal, so the EXTRA section is emitted in no-fill mode (`.nf`) to keep its columns.
- The SYNOPSIS line is ours (`man::synopsis`): clap_mangen 0.3.1 leaves out option values and repetition (`[--max-chars]`, `<URL>`), so it writes `[--max-chars <MAX_CHARS>]`, `<URL>...` (several words at once) and `[--exclude-domain <DOMAIN>]...` (the option repeated, one value each).
- `clap_mangen` is pinned to `=0.3.1`, the newest release that works with the locked clap 4.6.1 (0.3.2+ needs clap 4.6.6).

### Docs Command (`src/commands/docs.rs`)

`keenable docs [TOPIC] [CODE]` opens (or prints) a page of https://docs.keenable.ai. No API call, no config, no update check, not checked by `check_api_base`.

- `Topic` (a clap `ValueEnum`, case-insensitive, with aliases such as `auth`, `configure-mcp`) maps each topic to a path in `Topic::path`; no topic is `cli`. Anchors are Mintlify heading anchors (heading text lowercased, spaces as `-`, punctuation dropped): when a heading in the docs' `cli.mdx` is renamed, update the path here. An unknown topic is clap's exit 2, which lists the topics.
- `errors <CODE>` links `/errors#<code with _ as ->`, the catalog's `docs_url` pattern; the code is lowercased and `-` reads as `_`. A code with any other character, or a code after another topic, is a usage error (exit 2). A well-formed code not in `ERROR_CODES` still gets the URL, with a warning on stderr (a newer API can send codes this CLI predates). `ERROR_CODES` is a sorted copy of the codes in `tests/fixtures/error-catalog.json` (3 KB instead of embedding the 70 KB catalog); `catalog_codes_match_the_fixture` fails until it matches after a catalog refresh.
- When stdout is a terminal and `--print` isn't given, it opens the browser (`open::that`, through `open_or_print`, which takes the opener so tests can fake it) and prints `Opened <url>` (`ui::success`); if opening fails it warns and prints the URL on stdout. `tests/e2e/test_docs.py` covers both on Linux with a pseudo-terminal on stdout and fake `xdg-open` launchers. Otherwise it prints only the URL and a newline on stdout (`ui::stdout`), so `keenable docs errors invalid_api_key --print` is scriptable.

### Config Command (`src/commands/config_cmd.rs`)

`keenable config` manages CLI settings stored in `~/.keenable/config.json`.

```bash
keenable config                          # View all settings
keenable config set <key> <value>        # Set a value
keenable config get <key>                # Get a single value
keenable config unset <key>              # Remove a setting
```

Supported keys and allowed values are defined in `KNOWN_KEYS` in `config_cmd.rs`. Adding a new config key only requires adding an entry there. An unknown key or a value that isn't allowed is a usage error (exit 2, like clap's).

### Unauthenticated (Free Tier) Flow

All tool commands (`search`, `fetch`) work without login (fetch: up to 20 URLs and every option, as with a key; see Fetch Command). When no API key is configured:
- Requests go to `/v1/{search,fetch}/public` endpoints (IP-based rate limits)
- The daemon starts with a bare HTTP client (no `X-API-Key` header)
- Rate limit errors include a hint to run `keenable login` for higher limits

### Config & Path Resolution

Every path the CLI touches (config, credentials, daemon socket, MCP client configs) is resolved against `config::home_dir()`, which returns the `KEENABLE_HOME` env var when set and falls back to `dirs::home_dir()` otherwise. Set `KEENABLE_HOME` to relocate the entire `.keenable` tree — this is how the e2e suite isolates runs per-test (and the only reliable way on Windows, where `dirs::home_dir()` queries the real user profile and ignores `HOME`). Always go through `config::home_dir()`, never `dirs::home_dir()` directly.

### Daemon

The CLI uses a background daemon (`~/.keenable/daemon.sock`) to reuse HTTP connections.
Commands auto-start the daemon on first call. It auto-exits after 5 minutes of idle.

The daemon works with or without an API key (authenticated vs public endpoints).
It is automatically killed and restarted on `login` / `logout` so it picks up the new auth state.
There is one daemon per API base: `daemon.sock` / `daemon.pid` for the production API, `daemon-<12-hex FNV-1a of the base>.sock/.pid` for a `KEENABLE_API_URL` override, so switching bases never stops another base's daemon. `login` / `logout` stop all of them. A socket path at or over the OS limit (104 bytes on macOS) skips the daemon and goes direct.
Each connection starts with an `identity` handshake: current daemons answer with their `DaemonIdentity` (API base, `CARGO_PKG_VERSION`, and a build id from the executable's size + mtime, captured at daemon start), older ones with an untagged "Unknown command". Any difference counts as a mismatch, so a daemon left running across an upgrade or rebuild is replaced instead of silently dropping request fields it doesn't know (serde skips unknown fields). Accepted trade-off: two installs of the same version at different paths (e.g. Homebrew and the installer script) sharing one `KEENABLE_HOME` have different build ids, so alternating between them restarts each other's daemon; results stay correct, only the connection reuse is lost. On a mismatch the real request is never sent; `daemon_request` restarts that daemon once, then falls back to the direct path. Every response is also tagged and checked as a backstop. A daemon on an overridden base refuses untagged requests (older CLIs only know the default base). `stop_daemon` removes socket/pid files only if the pid file is unchanged, so a concurrently started replacement survives. The daemon accepts connections only from its own user (peer uid check on top of the 0600 socket), caps each connection's input at 1 MiB, and writes its pid file 0600; the stale-socket cleanup in `is_daemon_running` uses the same pid-file guard.

### API Base URL (`KEENABLE_API_URL`)

All API calls (search, fetch, public endpoints, key validation, status, login device flow) build URLs via `api::api_url()`, which uses `api::api_base()`: `KEENABLE_API_URL` when set, else `https://api.keenable.ai` (`DEFAULT_API_BASE_URL`). Rule: https only, except http to `localhost` or a loopback IP; trailing slashes are stripped, a path prefix is kept. Same variable as the SDKs, and the same core rule (https, or http to loopback); the CLI additionally rejects a query or fragment (the Go SDK does too, Python doesn't) and accepts any spelling of the loopback IPs (`127.1`, `[0:0::1]`), which the SDKs reject. `main` validates it before any API command and exits 1 with an error naming the variable and the fix — YAML (or JSON with `--json`) on stdout plus the one-line `ui::error_line` summary on stderr for search/fetch/monitors without `-p` and `status --json`, `ui::error` + `ui::hint` on stderr otherwise (`api::exit_invalid_api_base`). The MCP URL written by `configure-mcp` always uses the production base — an env override is never persisted into client configs. Never format URLs from the constant directly. A URL with a user or password is rejected without echoing it.

Bases are compared by scheme, host, port and path (`config::same_base`), so `https://api.keenable.ai:443` is production. Invalid-URL messages show any user or password as `***` (`api::redact_userinfo`).

**The stored key is bound to its base.** `api_key` is the production key (where every older key already lives); keys saved under a `KEENABLE_API_URL` override go into `api_keys: {base: key}`, so logging in under an override never replaces the production key. `config::set_api_key` and `config::remove_api_key` touch only the current base's key (`remove_api_key` returns the bases it kept, for logout to name). `config::get_api_key()` returns the key only when one was saved for the current base; `config::stored_key()` tells "no key" from "only the production key exists" (`StoredKey::OtherBase`) under an override, and search/fetch stop on the latter with exit 1 and a hint rather than sending the key or silently going anonymous. Never read `api_key` from the config directly. `configure-mcp` is the exception to "current base": it always writes the production MCP URL, so it uses `config::api_key_for(DEFAULT_API_BASE_URL)` and checks it with `api::validate_api_key_at(DEFAULT_API_BASE_URL, ..)`, never against an override.

**Redirects** (`net::redirect_policy`) are followed only within the same scheme, host and port, at most 5 hops: reqwest strips only the standard auth headers across hosts, and `X-API-Key` would otherwise follow.

**Config writes** go through `config::update_config` / `config::atomic_write`: `update_config` holds an exclusive lock on `config.json.lock` for the read-modify-write, so concurrent commands (two logins) don't drop each other's changes; a `config.json` that is not a JSON object is never overwritten (exit 1, "Not changing …"); `~/.keenable` is kept 0700 (`config::ensure_private_config_dir`); temp files are opened `create_new`; a symlinked target is written through, so the link survives.

**Pretty output** passes all text from the API or a web page through `ui::printable` (multi-line content) or `ui::one_line` (titles, URLs, dates), which drop control characters and bidi controls so a page can't drive the terminal. `ApiError::display()` applies the same filter, since its text comes from the server. Machine output goes through `ui::stdout` (via `output::print_machine`), and pretty result lines through `ui::out`, which writes through `ui::stdout` too; it ignores only a closed reader (`BrokenPipe`); any other write error exits 1.

Commands that bypass the daemon on purpose and go direct: `status`, `doctor`, `configure-mcp --verify`, `mcp` and `monitors` (always), `--api-key` / `KEENABLE_API_KEY` (the daemon's cached auth differs) and `--verbose` (so the proxy/CA view and full error chain it reports are the client's own, not the daemon's).

The daemon captures its environment when spawned. Each request carries `net::env_fingerprint()` (the proxy and CA env vars, `KEENABLE_APP_TITLE`, and the `SSL_CERT_FILE` / `SSL_CERT_DIR` metadata); a daemon whose fingerprint differs replies `restart`, stops accepting, lets in-flight requests finish (bounded) and exits, and that request goes direct. A transport failure seen through the daemon (except a timeout) stops it and is retried directly once, which also covers OS trust-store and system-proxy changes the fingerprint can't see. A keyed fetch (POST /v1/fetch) is the exception: it bills every page, and the failure may come after the API billed them, so it stops the daemon and returns the error instead (`bills_every_page`).

### Terminal UI Design (`src/ui.rs`)

All human-facing output uses the shared `ui` module for consistent styling. The 👀 emoji is the CLI's brand mark.

**Top-level steps** (used by `login`, `logout`, `configure-mcp`, etc.):

```
👀  keenable login                       ← ui::header()

   ✓  Discovered OAuth endpoints          ← ui::step_done()  — dimmed + strikethrough
   ✓  Opened browser                      ← ui::step_done()
   ✓  Logged in as user@example.com       ← ui::success()    — green

   Next: keenable configure-mcp --all       ← ui::hint()       — dimmed
```

**Sub-steps** (used by `configure-mcp` for per-client configuration):

All sub-items are prefixed with `-` and word-wrapped so continuation lines align with the text start (at column 12).

```
   Claude Code                                    ← ui::label()
      - ✓  No conflicting search MCPs             ← ui::sub_done()    — dimmed + strikethrough
      - ⚠  Different API key configured           ← ui::sub_warning() — yellow
      - ✓  Keenable MCP: added                    ← ui::sub_success() — green
      - ⚠  We recommend disabling standard        ← ui::sub_hint()    — ⚠ yellow, text dimmed
            search & fetch tools in Cursor…              (continuation aligned at column 12)
```

**All helpers:**

| Helper | Use for | Style |
|---|---|---|
| `ui::header(cmd)` | Start of every command | 👀 + bold |
| `ui::step_done(msg)` | Completed intermediate step | dimmed + strikethrough |
| `ui::success(msg)` | Final result / positive outcome | green ✓ |
| `ui::error(msg)` | Failure | red ✗ |
| `ui::error_line(msg)` | YAML/JSON-mode stderr summary for scripts | `error: …`, one line, unstyled, never wrapped |
| `ui::warning(msg)` | Non-blocking concern | yellow ⚠ |
| `ui::warning_line(msg)` | YAML/JSON-mode stderr warning for scripts | `warning: …`, one line, unstyled, never wrapped |
| `ui::hint(msg)` | Next-step suggestion (dropped by `-q`, like `header`, `warning`, `warning_line`, `info`; wrap an error's hints in `ui::loud`) | dimmed |
| `ui::gap()` | Blank line between pretty blocks (dropped by `-q`) | — |
| `ui::info(msg)` | Neutral info, section labels | plain |
| `ui::label(msg)` | Section header | bold |
| `ui::sub_done(msg)` | Sub-step completed (extra indent) | dimmed + strikethrough |
| `ui::sub_success(msg)` | Sub-step positive (extra indent) | green ✓ |
| `ui::sub_warning(msg)` | Sub-step warning (extra indent) | yellow ⚠ |
| `ui::sub_error(msg)` | Sub-step failure (extra indent) | red ✗ |
| `ui::sub_hint(msg)` | Sub-step recommendation (extra indent) | ⚠ yellow icon, text dimmed |
| `outln!(…)` / `ui::out_indented(text, indent)` | Pretty result content of a tool command, on **stdout** (`outln!` is a crate macro in `main.rs` over `ui::out`) | styled only when stdout is a terminal and `NO_COLOR` is unset or empty (no-color.org); otherwise escape sequences are stripped |

- All human output goes to `stderr` (`eprintln!` or the `ui::` helpers above), except the result content of pretty `search` / `fetch` / `monitors`, which goes to stdout through `outln!` / `ui::out_indented`. `main.rs` redefines `eprintln!` / `eprint!` for the whole crate so a closed stderr (`2>&1 | head`) drops output instead of panicking; machine output goes through `output::print_machine` → `ui::stdout`
- Pretty search/fetch/monitors output uses `ui::header()` (stderr) and `outln!` / `ui::out_indented` for the results; text from the API or a page still goes through `ui::printable` / `ui::one_line` first
- Colors: the `colored` crate turns styling on only when **stdout** is a terminal (and `CLICOLOR` / `NO_COLOR` / `CLICOLOR_FORCE` allow it), for stderr too; that is unchanged. `ui::out` additionally strips escape sequences unless stdout is a terminal and `NO_COLOR` is unset or empty, so `-p | cat` never gets escape bytes on stdout, even with `CLICOLOR_FORCE`
- `TERM=dumb`: colored 2.x ignores `TERM`, so `main` calls `ui::apply_term_env` first, which sets `colored::control::set_override(false)` under `TERM=dumb` unless `CLICOLOR_FORCE` forces colour (set and not `"0"`, colored's own rule; `plain_terminal_for`); `ui::stdout_styled` is false then too. Cursor movement (`save_cursor`, `restore_and_clear`, `step_done_replace`) is never emitted under `TERM=dumb`, whatever `CLICOLOR_FORCE` says (`cursor_escapes`). `tests/quiet_term.rs` checks it with a pseudo-terminal on stdout (`libc::openpty`, a unix dev-dependency)

**When adding or modifying commands**, always use `ui::` helpers rather than raw `println!`/`eprintln!` with ad-hoc formatting.

### Network: Proxies and Certificates (`src/net.rs`)

Build every HTTP client through `net::client_builder()` (or the `api::api_key_client` / `bare_client` helpers, which add `X-Keenable-Title`), never `reqwest::Client::new()`. Out of scope: `keenable update` downloads through axoupdater's own reqwest client, which this does not cover (`keenable update --check` and the update notice fetch the version through `net::client_builder()`). `tests/tls_proxy.rs` runs the binary through a local TLS-intercepting proxy to check trust, and `tests/e2e/test_network.py` covers the error output, proxies and `--verbose`.

- **Trust:** bundled Mozilla roots + the OS certificate store. `SSL_CERT_FILE` / `SSL_CERT_DIR` (PEM) replace the OS store when set; the bundled roots always stay. Empty values are removed in `main` before the runtime starts and count as unset. An unusable `SSL_CERT_FILE` is an `Invalid SSL_CERT_FILE` error naming the file (exit 1); `login` and `configure-mcp` check it before key validation so it isn't mistaken for a network blip.
- **Proxy:** reqwest honors `HTTPS_PROXY` / `https_proxy`, `ALL_PROXY` / `all_proxy`, `HTTP_PROXY`, `NO_PROXY` / `no_proxy`, and with the `system-proxy` feature the macOS/Windows proxy settings. Never call `.no_proxy()`. Proxy passwords are never printed.

### Error Handling

- All human output to `stderr` via `eprintln!` or `ui::` helpers; machine output to `stdout` via `output::print_machine` (pretty result content via `outln!` / `ui::out_indented`)
- Exit with code 1 on errors. `search` / `fetch` exit with the code for the failure (`api::exit_code`, from `ApiError::exit_code()`): 3 authentication or permission, 4 rate limited, 5 out of credits, 6 target (the fetched page or site failed), 7 network (transport, no HTTP response), 8 invalid request, 9 server error (retry later: any `api_error`, or a 5xx from an older server), 1 anything else (local setup errors); 2 stays clap's usage error. The v1 `type` decides when the server sent one (`private_url_not_allowed` is an invalid request, not a permission error; of the `billing_error`s only `insufficient_credits` is 5, the x402 payment errors are 1); older servers fall back to the status. `every_catalog_code_has_its_expected_exit_code` checks every catalog code against a hand-written table (`EXPECTED_EXIT_CODES`); after refreshing the catalog, add any new code there and to `ERROR_CODES` in `commands/docs.rs` (`catalog_codes_match_the_fixture`)
- Always suggest the fix (e.g., "Run `keenable login` first") — use `ui::error()` + `ui::hint()`
- API errors use the `ApiError` struct (`src/api.rs`) which parses the backend's flat error body: the legacy `{error, message, retryAfter}` plus the error format v1 fields `type`, `code`, `fix`, `docs_url` (and `retry_after_seconds`). The v1 fields are optional: older servers don't send them, and nothing changes then
- Transport errors keep their `source()` chain: build them with `ApiError::from_transport`. Pretty mode prints a `Cause:` line (the full chain with `-v`) via `ApiError::print_details()`; YAML adds `cause` and `hint` fields. Hints point at `SSL_CERT_FILE` for certificate errors and at `HTTPS_PROXY` / `NO_PROXY` for connect, proxy and timeout failures, naming the host of the failed request (`net::describe_at`: an explicit host, else `net::request_host`: the request URL, else the API base; an IPv6 address without brackets), never a hard-coded `api.keenable.ai`
- In YAML and JSON mode, errors are output as a structured object to stdout (YAML, or one line of JSON with `--json`: the same keys either way, built by `ApiError::to_machine_value`: `to_yaml_value` plus `hint` and `billing_url`), plus a one-line `error: ...` summary on stderr (`ui::error_line` of `ApiError::summary_line`: `display()`, plus ". Retry after …" on a 429 with a retry time; never wrapped, never styled) so scripts that only watch stderr see the failure. The YAML keys: `error`, `type`, `code`, `message`, `fix`, `retry_after`, `rate_limit_reset` (the API's `X-RateLimit-Reset` on a 429), `docs_url`, `request_id` (the API's `X-Request-Id`, for support), `cause` (transport errors only), a `hint` with the next step, and last `billing_url` (`ApiError::billing_url`): only for out of credits (exit 5) and the caller's own keyless 429s (not `search_rate_limited` / `fetch_rate_limited` or a target's 429), the body's `billing_url` when it is https, else `CONSOLE_URL`; the daemon forwards the body's value (covered end to end, offline, against a loopback stub API by `tests/rate_limit_errors.rs` and `tests/e2e/test_rate_limit_errors.py`). `type`/`code`/`fix`/`docs_url` appear only when the server sent them; the legacy keys never change. New keys go after the existing ones
- In pretty mode, errors use `ui::error()` + `ui::hint()` to stderr, plus `Add credits: <billing_url>` when credits are out, and `Docs: …` and `Request ID: …` hints when the API sent them
- The vendored backend catalog (`tests/fixtures/error-catalog.json`, a copy of the backend's `docs/error-catalog.json`) drives the error tests in `api.rs`; refresh it by copying the backend file over it
- Hints come from `ApiError::hint(authenticated)`. The CLI's own hint, by status, comes first (it names CLI commands such as `keenable login`); the server's `fix` fills in only for statuses the CLI has no hint for, and replaces the CLI hint for codes whose cause the status hint gets wrong (`ApiError::status_hint_misleads`: any `target_error`, `private_url_not_allowed`, `payment_required`, `payment_settlement_failed`, the Keenable-side 429s `search_rate_limited` and `fetch_rate_limited`, and `prompt_input_too_long`, a 422 caused by the page's length rather than the request, `public_domain_requires_api_key`, a 429 that only a key fixes, and the Monitors 403s `monitors_not_enabled` and `monitor_limit_reached`, which are not the key's or plan's fault) when the server sent a `fix`. A 429 that takes the server `fix` leads with the retry time ("Retry after 2s. …"). `ApiError::retry_phrase` formats a `Retry-After` of 60s or more with `api::human_wait`: the two largest units, then the exact seconds ("Retry after 10m 22s (622s)", "Retry after 1h 2m (3720s)"); under 60s it stays "Retry after 2s". An `X-RateLimit-Reset` time is shown as sent. `authenticated` is whether the failed request was sent with a key, captured at send time (the direct path knows which key it used; the daemon adds `authenticated` to forwarded errors), never re-read from config afterwards (except for daemons too old to report it), so a concurrent login/logout can't flip the hint:
  - 401 / 400 "Authentication failed" → `keenable login`
  - 400 / 422 → fix the request (the message says what was rejected); retrying unchanged fails
  - 402 → out of credits, add credits at the `billing_url` (the body's https `billing_url`, else https://keenable.ai/console), so the hint and the key name the same page
  - 403 → anonymous: `keenable login` (the feature needs an account); authenticated: the key or plan does not allow this — `keenable login` if the key was revoked, else check the plan at the console
  - 429 → both auth states lead with "Retry after <Retry-After seconds | X-RateLimit-Reset time>" when the API sent either (Retry-After wins); anonymous: "Retry after …, or run `keenable login` for a higher limit."; authenticated: "Rate limit reached for your API key. Retry after …, or run `keenable login` to switch accounts." ("Retry later" when no time was sent, in both)

### Help Text & Hints

Every command and subcommand **must** have an `after_help` with:
- Usage examples showing common invocations
- Hints about related commands or next steps (e.g., "After login, run: keenable configure-mcp --all")
- For tool commands, show both default (YAML) and `-p` examples

When adding or modifying a command, always update its help text to stay current, then regenerate the man pages: `cargo run -- man --dir man/man1` (see Man Pages).

### Configure MCP Command (`src/commands/configure_mcp.rs`)

`keenable configure-mcp` detects AI clients and shows their configuration status. Client-specific flags trigger configuration.

**Output layout:**
Both modes share a common structure: a "Keenable CLI" section (API key check) followed by a "Your Clients" section.

```
👀  keenable configure-mcp

   Keenable CLI
   ✓  API key is valid              ← ui::success() — green

   Your Clients
   ✓  Claude Code                   ← green, fully configured
   ⚠  Cursor                        ← yellow, configured with issues
      ⚠  Different API key          ← ui::sub_warning()
      We recommend disabling ...    ← ui::sub_hint() — dimmed
   ✗  OpenCode                      ← red, not configured
```

**Two modes:**
- **Status mode** (`keenable configure-mcp`) — shows "Keenable CLI" API key status + "Your Clients" with per-client status (✓ done / ⚠ issues / ✗ not configured) and sub-items for issues and recommendations.
- **Configure mode** (`keenable configure-mcp --cursor`, `--all`, etc.) — same pre-flight, then configures selected clients with interactive confirmation.

**`--verify`** (with client flags and `--yes`, or alone after status mode): after configuring (skipped when the confirmation is cancelled), one `POST /v1/search` (`{"query": "keenable", "max_results": 1}`) to the production base, never an override, direct, 30s timeout, with the key the clients hold: after configuring, the key the pre-flight settled on (the production key from `config::api_key_for(DEFAULT_API_BASE_URL)`, or none when the server rejected it, since the clients were just rewritten keyless); alone (status mode, nothing rewritten), each distinct key the configured clients hold (`keys_held_by_clients`; keyless entries search keyless; the header name matches case-insensitively), one search each, labeled `Verify (<clients>)`, keys never shown and masked in server errors (`status::redact`); a key is only taken from an entry pointing at the production MCP URL, and an entry pointing elsewhere or a config that can't be read is `Verify: not checked: …` and fails verify without sending anything; with no client configured, the stored production key, even when the pre-flight found it rejected. So a revoked key fails verify with the `keenable login` hint instead of passing keylessly; any failed search exits 1. Keyless it is `/v1/search/public`. Success is `ui::success("Verify: search ok (N ms)")`; a failure is `ui::error` + cause + hint + request id, and exit 1.

**Pre-flight (Keenable CLI section):**
1. API key exists → `ui::error()` + `ui::sub_info()` with fix hint if missing
2. API key is valid (pings search API) → `ui::error()` + `ui::sub_info()` if invalid

**Client detection:**
- Supported: Claude Code, Cursor, Devin Desktop (`~/.config/devin/mcp_config.json`, URL under `url`), Windsurf (legacy `~/.codeium/windsurf/mcp_config.json`, URL under `serverUrl`), Codex, OpenCode
- Detection: parent directory of config file exists

**Client-specific flags:**
`--claude-code`, `--cursor`, `--devin`, `--windsurf`, `--codex`, `--opencode`, `--all`

**Status mode per-client display:**
- **✓ green**: fully configured, no issues. May show dimmed `sub_hint` recommendations.
- **⚠ yellow**: configured but has issues (wrong API key, duplicate entries, conflicting MCPs, standard tools not disabled). Issues shown as `sub_warning` sub-items.
- **✗ red**: not configured. Shows dimmed hint with configure-mcp command.

**Client-specific recommendations** (shown as `sub_hint` under configured clients):
- **Cursor**: "We recommend disabling standard search & fetch tools in Cursor Settings → Tools" and "We recommend setting a custom rule to use Keenable search"

**Plan (`ConfigurePlan`, `print_plan`):** before the prompt, and also under `--yes`, configure mode prints "Planned changes": each target client with the files it writes, and (Claude Code, without `--keep-builtin-tools`) each project `.claude/settings.local.json` whose allow list holds a standard tool (`scan_project_allow_lists`: `~/dev`, `~/projects`, `~/src`, `~/repos`, `~/work`, `~/code` 3 levels deep, and `~`; first `PLAN_MAX_FILES`, then "and N more"; files that can't be parsed are named as left untouched, and they make the run exit 1: they may still allow a standard tool, and they count as a permission change for the gate). Paths show as `~/…` with `/` on every platform (`display_path`). The project step acts on exactly the files the plan listed, re-reading each; one that no longer parses fails the run. When the plan found no Claude Code permission change, configure makes none (the gate decision was based on it). Before the plan, `config::ensure_config_can_be_written` (`check_config_writable`: parses, and a file can be created there) checks that config.json can take the rollback records written after each client write. The plan's hint says reset undoes the permission changes, and that replaced or duplicate MCP entries are not backed up.

**Per-client configuration (when a flag is set):**
1. **Duplicate cleanup** — removes non-`keenable` entries pointing at `api.keenable.ai` or `api-test.keenable.ai`.
2. **Keenable MCP entry** — adds or updates the `keenable` MCP entry with correct URL and API key.
3. **Standard tools** (Claude Code, OpenCode; skipped with `--keep-builtin-tools`) — adds `WebSearch` and `WebFetch` to `permissions.deny` in `~/.claude/settings.json` (the file Claude Code reads; legacy denies in `~/.claude.json` are migrated out) and removes them from the allow lists of `~/.claude.json`, `~/.claude/settings.json` and the plan's project files. Tools it added to the deny list are recorded in `~/.keenable/config.json` (`managed_deny_tools`) so reset restores only those; allow entries it removed are recorded per file (`managed_allow_removals: [{path, tools}]`, written only after the file's write succeeded) so reset puts them back. Any failed read or write here (settings.json, a project file) makes `configure_ide` return false: "Some clients could not be configured", exit 1. `--keep-builtin-tools` is remembered per client (`keep_builtin_tools: [flag]`, cleared by a run without it and by reset), so status mode and `doctor` show "Built-in search tools kept on" instead of the "not disabled" issue (`standard_tools_issue`; `ClientReport::builtin_tools_kept`, in doctor's JSON only when true). A keep run on a fresh setup (no Keenable entry yet) records that configure owns no deny (`managed_deny_tools: []`, `opencode_deny_managed: false`), so reset leaves the user's denies; on an older setup without a record it records nothing, so reset keeps removing the denies configure made. A non-keep run that writes OpenCode's deny records `opencode_deny_managed: true`; reset restores OpenCode unless the record is `false`. After undoing Claude Code's denies, reset sets `managed_deny_tools` to `[]` (not removed) while allow entries are still pending, so a retried reset never falls back to "remove both"; it is removed once nothing is left.
4. **Conflicting MCPs** — warns about known search MCPs (`brave-search`, `tavily`, `exa`, etc.) but does not auto-remove them.

**Change log (`src/commands/change_log.rs`):** every client config file `configure-mcp` or `reset` writes goes through `write_logged`, which appends one line to `~/.keenable/changes.jsonl` (0600): `{unix_time, command, client, file, changes}`, where `changes` is `change_log::diff` of the file before and after: `{op: add|remove|set, key: "permissions.deny", value?, previous?}`, list items one by one. Entries under the client's `servers_key` are reported by name only (`mcpServers.keenable`), never with a value: they can hold the API key. A failed log write is a warning, not a failure.

**Interactive confirmation:**
Before modifying configs, after the plan, asks "Make the changes above?" with three options: "Proceed", "Proceed and don't ask again", "Cancel". The "don't ask again" preference is stored in `~/.keenable/config.json` as `skip_setup_confirmation: true`, a `KNOWN_KEYS` entry (boolean), so `keenable config` shows it and `keenable config unset skip_setup_confirmation` (hinted right after choosing it) turns the question back on.

**Self-modification gate:** when `CLAUDECODE` is set (non-empty, not `0`; Claude Code sets it in the commands it runs) and the run would change Claude Code's permissions (`ConfigurePlan::changes_claude_code_permissions`: Claude Code targeted without `--keep-builtin-tools`, and `claude_permissions_need_change` or planned project files; an unreadable file counts as a change), or a `reset` would change them (`claude_reset_plan`: recorded denies still in settings.json, legacy denies in `~/.claude.json`, or pending allow restores; `print_reset_plan` lists them before the prompt and under `--yes`; `reset_ide` then makes only those changes: denies in `plan.denies`, legacy denies only when listed, allow restores only for listed files, so a file changing after the plan can't widen an approval), only `--yes` or an answered prompt proceeds (`gate`, shared by `confirm_configure` and `confirm_reset`): `skip_setup_confirmation` and `KEENABLE_YES` are ignored for that run, the prompt drops "don't ask again", and the non-terminal refusal's hint doesn't mention `KEENABLE_YES`. The e2e `Runner` removes `CLAUDECODE` from the inherited environment. Every non-terminal refusal's hint says to confirm the changes with the user before re-running with `--yes`.

**Non-interactive use:** `configure-mcp` and `reset` accept `-y`/`--yes` to skip the confirmation prompt (CI, headless agents); a truthy `KEENABLE_YES` does the same (not for `monitors delete`, see Monitors Command). Without either (and, for `configure-mcp` only, without the saved `skip_setup_confirmation`), a non-TTY stdin exits 1 with a hint naming both instead of hanging on the prompt: deliberately not relaxed further, since these commands write users' client configs.

**Environment switches** (`src/env.rs`): `env::switch_on(name)` is the one parser: `1`/`true`/`yes`/`on` (any case, trimmed) are on; unset, empty, `0`/`false`/`no`/`off` are off; anything else is off with a one-line `warning: ignoring NAME="value": …` on stderr. `KEENABLE_YES` is OR-ed with `--yes` by `env::yes_or(yes)` where the prompt would be shown (`confirm_configure`, after the saved `skip_setup_confirmation`; `confirm_reset`; `setup::confirm`; never `monitors::delete`), so a status-only `configure-mcp` / `reset` never reads it or warns about its value, and it is read only when nothing before it already skips the prompt. It applies with a terminal too, like `--yes`. `KEENABLE_NON_INTERACTIVE` (`env::non_interactive()`) is read only for a plain `login` (no `--api-key`, no `--complete`), which `apply_non_interactive_env` turns into `login --non-interactive` before anything else runs. There is no global `--non-interactive` flag on purpose: most commands would ignore it; the env var is the global switch. Neither variable changes any default when unset. The e2e `Runner` and the Rust stub tests remove both from the inherited environment.

**Adding a new client:** Add an `IDEDef` entry to `all_ides()` in `ide.rs` with `flag`, config path, `servers_key`, and `entry_style`. Also add the corresponding `--flag` to both `ConfigureMcp` and `Reset` commands in `main.rs`. If the client needs recommendations, add them to `show_recommendations()` in `mcp_common.rs`.

### Reset Command (`src/commands/reset.rs`)

`keenable reset` is the inverse of `configure-mcp` — removes Keenable MCP entries and restores default settings.

**Two modes:**
- **Status mode** (`keenable reset`) — shows "Your Clients" section listing clients that have Keenable configured, with per-client reset hints.
- **Reset mode** (`keenable reset --cursor`, `--all`, etc.) — removes Keenable from selected clients with an interactive confirmation prompt.

**Per-client reset:**
1. Removes the `keenable` MCP entry from the IDE config.
2. Removes any other entries pointing at `api.keenable.ai` / `api-test.keenable.ai`.
3. **Claude Code only**: removes from `permissions.deny` the tools recorded in `managed_deny_tools` (all of `WebSearch`/`WebFetch` when no record exists) to re-enable standard tools without undoing denies the user set independently. Cleans up empty `deny`/`permissions` objects. Then re-adds the allow entries recorded in `managed_allow_removals` (`restore_allow_lists`, which edits `~/.claude.json` in memory, since reset already holds it, and reads and writes every other file); a file that is gone (`~/.claude.json` included: it is never recreated just to re-allow) is skipped with a warning and forgotten; one that can't be read or parsed, or a failed write, keeps its record and fails the reset (exit 1). Reset targets Claude Code while records remain (`has_pending_claude_records`), even without a Keenable entry, so a failed reset can be retried.

### Shared IDE Module (`src/commands/ide.rs`)

Contains IDE definitions (`IDEDef`, `all_ides()`), config read/write helpers, and MCP entry utilities shared by both `configure-mcp` and `reset`.

### Adding New Commands

1. Create the command in `src/commands/`
2. Add it to `src/commands/mod.rs`
3. Add the clap variant in `src/main.rs` with `after_help` containing examples and hints
4. If it's a tool command (agent-facing), default to YAML output and support `--json`, `--fields`, `--jq`, `-q`/`--quiet` and `-p`/`--pretty` (conflicting) through `output::Output`, printing successful answers with `output::print_result` and the right `filter::Shape`; pretty result content goes to stdout via `outln!` / `ui::out_indented`; take `-p`/`--json` by flattening `OutputArgs`
5. If it makes API calls, route through the daemon (supports both auth and unauth)
6. Tool commands should accept `--api-key` for one-off use without stored config; build HTTP clients via `net::client_builder()` (see Network)
7. Tool commands should work without login (use public endpoints when no API key)
8. Use `ui::` helpers for all human output (see Terminal UI Design above)
9. All human output (headers, warnings, hints, errors, prompts) to `stderr`; only machine-readable output (YAML/JSON) and pretty result content to `stdout`

### Browser Callback Pages (`assets/`)

OAuth login callback pages (`login_success.html`, `login_failure.html`) are embedded at compile time via `include_str!`. They match the Keenable landing site's design system (Crimson Pro headings, EB Garamond body, `#f8f7f4` background, inline logo SVG). Keep them self-contained — no external assets except Google Fonts.

## Packaging and Distribution

Releases are built by cargo-dist **0.31.0** (`cargo-dist-version` in `dist-workspace.toml`). `release.yml` is generated by `dist generate` but carries hand edits (its name, the `workflow_dispatch` trigger, the `tag` step; `allow-dirty = ["ci"]`), so `dist generate` refuses to run on it. To change dist config: run `dist generate --mode ci` in a scratch copy of the repo with `allow-dirty` commented out, once before and once after the config change, and apply the difference between the two generated files to the real `release.yml` by hand.

- **Targets:** macOS (x86_64, aarch64), Linux gnu + musl (x86_64, aarch64), Windows x86_64 and aarch64. `aarch64-pc-windows-msvc` builds on a `windows-2025` runner (`github-custom-runners`), cross-compiled from x64; the `windows-arm64-build` job in `ci.yml` builds it on every PR.
- **Installers:** shell, PowerShell, Homebrew (published to `keenableai/homebrew-tap` through a tap PR, see RELEASE.md) and npm. The npm installer builds `keenable-cli-npm-package.tar.gz` (package name `keenable-cli`, `npm-package`; the unscoped `keenable` on npm is the TypeScript SDK), a release asset, published to the npm registry by `publish-npm` (`"npm"` in `publish-jobs`; dist's generated job applied by hand to the hand-edited release.yml, plus a clear error when the `NPM_TOKEN` secret is missing and a skip when the version is already published, so "Re-run failed jobs" works). `announce` waits for it, so a release without the secret stops before its notes: add the secret first. `npx --yes --package keenable-cli keenable` runs it.
- **Attestations:** `github-attestations = true` adds an `actions/attest-build-provenance` step to `build-local-artifacts`, which gets job-level `id-token: write`, `attestations: write`, `contents: read`. Archives are attested, the global artifacts (installers, npm package, formula) are not.
- **Homebrew:** dist 0.31's formula has no settings for man pages, completions or a `test do` block: it installs the binary and puts the rest of the archive (`man/`) in `pkgshare`. Changing that means editing the formula in the tap after each release, or a post-publish job.
- **GitHub Action** (`action.yml`, tested by `.github/workflows/action.yml` on Linux, macOS and Windows with `latest` and a pinned tag, no API calls): `version` (`latest` or a version, checked against a version pattern before it goes into a URL) and `api-key` (optional). It downloads the release's `keenable-cli-installer.sh` / `.ps1`, runs it with `KEENABLE_CLI_UNMANAGED_INSTALL=$RUNNER_TEMP/keenable-cli` (flat layout, no PATH or profile edits, no receipt, so `keenable update` does not apply), adds that folder to `GITHUB_PATH`, and pipes the key to `keenable login --api-key -` (masked, never in argv; login validates it against the API and saves it anyway on a network error). Inputs reach scripts only through `env:`, never `${{ }}` inside `run:`. Only `actions/*` actions may be used (the repo's Actions policy).
- `tests/packaging.rs` checks these pieces (targets, attestations and their permissions, npm built but not published, the action's inputs and that no `run:` expands an expression, `actions/*` only, the Dockerfile's non-root entrypoint), so a regeneration or edit that drops one fails `cargo test`.
- **Docker:** `Dockerfile` builds with `rust:1-bookworm` and runs on `gcr.io/distroless/cc-debian12:nonroot` with `KEENABLE_HOME=/home/nonroot` and `ENTRYPOINT ["keenable"]`. The `docker` job in `ci.yml` builds it and runs `--version`. Nothing pushes an image: a registry and its credentials are an open decision.

## Public Docs and SDK

Every user-facing change ships with its docs. A change is user-facing when it alters a command, a flag, an output format, an error message, or what `configure-mcp` writes into a client's config. For example, a new flag such as `--max-chars` or a new key in the YAML output is user-facing; an internal refactor, a new test, or a dependency bump that changes no behavior is not.

The API surface is the Keenable HTTP API the SDKs wrap: endpoints, request parameters, response fields, error bodies and response headers. Changing how the CLI calls an endpoint without changing the request or response is not an API surface change.

When it is unclear whether a change is user-facing or touches the API surface, treat it as if it does and ask the user (or the PR reviewer) to confirm.

- **Changelog:** add a line under `## Unreleased` in `CHANGELOG.md` (mark a change that can break a script **Breaking**). The Cut release workflow renames that heading to the version, and dist uses the section as the GitHub release notes.
- **Docs:** update [keenable-external-docs](https://github.com/keenableai/keenable-external-docs) in the same change set: open a docs PR alongside this one and link it in the description.
- **SDK:** if the change touches the API surface, also update [keenable-sdk](https://github.com/keenableai/keenable-sdk) (Python, TypeScript and Go), or open an issue there when it can't land in the same change set.
- **Docs reference the SDKs.** Code examples use the official SDKs, with the HTTP API (curl) shown next to them. If the docs describe something the SDK can't do, that's an SDK gap: fix it or file an issue.
- **New user-facing features ship with docs; existing ones are documented, not removed.** If you find an existing user-facing feature that has no docs, document it. Never remove or rename an existing command, flag, output field or key, error message, or `configure-mcp` entry without the user's explicit confirmation: propose the removal in the PR description and wait for the user to approve it.
