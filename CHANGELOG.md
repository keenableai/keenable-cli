# Changelog

User-facing changes to the Keenable CLI. Each release's section is also its
[GitHub release notes](https://github.com/keenableai/keenable-cli/releases).
**Breaking** marks a change that can break a script written for the previous
version.

Add your change under "Unreleased" in the same PR. The release workflow turns
that heading into the version number.

## Unreleased

- **`-q` / `--quiet`** for `search`, `fetch` and `monitors`: no warnings,
  hints, notes ("No results found."), balance line, `-p` header or update
  notice on stderr, including the retry notices and the `--fields` missing-key
  warning. Errors (their hints and request id too), exit codes, stdout,
  prompts and a new monitor's one-time webhook secret still print. The
  warnings an answer carries stay in its YAML / JSON.
- **`TERM=dumb`** turns off colour and cursor movement on stderr and stdout,
  even on a terminal (unless `CLICOLOR_FORCE` forces colour).
- **Batch search**: `keenable search --batch "q1" "q2"` runs one search per
  query (up to 100, at most 4 in flight, retries applying to each), and
  `--batch -` reads one query per line from stdin (blank lines and `#` lines
  skipped). Output is JSON Lines, one object per query in input order:
  `{"query": ..., plus the response}` or `{"query": ..., "error": {...}}`;
  `--fields` / `--jq` apply per line, and `-p` prints each query's results
  under its own label. The run fails only when every query failed, and stops
  sending searches once the reader of stdout goes away (`| head -1`). `--jsonl`
  prints a single search as such a line. `keenable search a b` without
  `--batch` is still refused, now with a tip naming `--batch`.
- `keenable search -` with several lines on stdin still joins them into one
  query, and now says so on stderr: `warning: N lines on stdin were joined
  into one query; use --batch to run one search per line`.
- `keenable fetch --jsonl`: with several URLs, one JSON line per page or
  `{url, error}` instead of the `results` object.
- Keyless `fetch` takes up to 20 URLs in one call and every option
  (`--schema`, `--links`, `--images` too), the same as with a key, printed like
  a keyed multi-URL fetch; it no longer stops with `API key required`. The call counts once toward the
  keyless per-second limit and each URL once toward the hourly limit. Needs
  the API with keyless 20-URL fetch; an older API answers more than 10 URLs
  with its own `invalid_parameter` error (exit 8).
- **`keenable mcp`**: a local stdio MCP server for clients that only start
  stdio servers (Claude Desktop and others), without Node.js. It forwards
  each JSON-RPC message on stdin to Keenable's hosted MCP server (`/mcp` with
  an API key, `/mcp-public` without) and writes the answers to stdout, one
  JSON line each. Client config: `{"command": "keenable", "args": ["mcp"]}`.
  The key comes from `--api-key`, `KEENABLE_API_KEY` or `keenable login`.
- **More ways to install.** Releases now include Windows on Arm
  (`aarch64-pc-windows-msvc`, picked by the PowerShell installer) and an npm
  package, so `npx --yes --package
  https://github.com/keenableai/keenable-cli/releases/latest/download/keenable-cli-npm-package.tar.gz
  keenable --version` runs the CLI without installing it (it is not on the npm
  registry yet). A GitHub Action (`uses: keenableai/keenable-cli@main`, inputs
  `version` and `api-key`) installs the CLI in a workflow with the official
  installer and can save a key with `keenable login --api-key -`. A
  `Dockerfile` builds a small container image (`docker run --rm keenable search
  …`); no image is published.
- Release archives carry GitHub build provenance: check one with
  `gh attestation verify <archive> --repo keenableai/keenable-cli`.
- **Retries and timeouts** for `search` and `fetch`. A rate limit (429), a
  server error (5xx) or a network error is now retried twice by default, with
  backoff (1s, 2s, 4s, up to 8s); a 429 waits for its `Retry-After` when that
  is 30 seconds or less, and a longer one fails at once with the retry time as
  before. Each retry prints `warning: … retrying in Ns (retry 1 of 2)` on
  stderr. A timeout is not retried, and a keyed fetch retries only a 429,
  since it bills every page. `--retries N` (0 to 10, default 2) sets how many
  retries; `--retries 0` restores the old single attempt. `--timeout SECS` (1
  to 300, default 60) sets how long one attempt may take, so a stalled server
  fails in seconds instead of a minute.
- An HTTP error whose body names no error (an empty 500, a gateway's HTML
  page) now says which status came back: `Request failed (HTTP 500 Internal
  Server Error)` instead of `Request failed`. The `error` key still starts
  with `Request failed`.

## 0.12.0 - 2026-11-30

- **Agent skills**, built on the skills @elliottwaves-20 proposed in #147
  (thank you!). The new `skills/` folder holds five skills that teach coding
  agents to use the CLI: `keenable` (a router for any live-web task),
  `keenable-search` (`keenable search`), `keenable-fetch` (`keenable fetch`),
  `keenable-research` (multi-source research with citations) and
  `keenable-docs-lookup` (current docs before writing code). They pre-approve
  only read-only commands (`keenable search` / `fetch`, and `status`,
  `doctor` in the router), never `configure-mcp`, `reset` or `monitors`.
  Install them with `npx skills add keenableai/keenable-cli`, or with the new
  `keenable setup skills`, which installs the skills built into the binary,
  so they always match the installed CLI: for every detected agent (Claude
  Code, Codex, Cursor, Gemini CLI, OpenCode, Windsurf, Devin, GitHub
  Copilot) or the ones named with `--agent`, at user level or with
  `--project`. An absolute `CLAUDE_CONFIG_DIR` (Claude Code) or
  `XDG_CONFIG_HOME` (OpenCode, Devin) moves the user-level folder when
  `KEENABLE_HOME` is not set; project folders stay in the project. It lists
  what it writes and asks first (`--yes` or `KEENABLE_YES=1` skips the
  question, except that installing into Claude Code from inside Claude Code
  needs `--yes`; `--dry-run` changes nothing), leaves folders it did not
  install alone unless `--force`, never writes or deletes through a link at
  or inside a skill folder (a linked skills folder, such as
  `~/.claude/skills`, is followed, and the plan shows where it leads),
  records each skill file it owns (writes, or takes over with `--force`) in
  `~/.keenable/config.json`, logs each file it changes in `changes.jsonl`,
  and
  `--remove` deletes exactly those files. After `keenable update`, run the
  same install command again (same `--agent` / `--project`) to update the
  skills. `keenable setup` shows whether each agent
  (and each project it installed into) has the skills and whether they are
  up to date. `keenable setup mcp` is `keenable configure-mcp`. `keenable
  docs skills` opens the docs.
- `configure-mcp` lists what it will change before changing it: each client
  with the files it writes, and each project `.claude/settings.local.json`
  whose allow list loses `WebSearch` / `WebFetch` (the first 10, then "and N
  more"). The list is printed under `--yes` too, and the prompt asks "Make
  the changes above?".
- Every client config file `configure-mcp` or `reset` changes gets a line in
  `~/.keenable/changes.jsonl`: `unix_time`, `command`, `client`, `file` and
  `changes` (`{"op": "add" | "remove" | "set", "key", "value", "previous"}`).
  MCP server entries are logged by name only, never with their key.
- `reset --claude-code` (or `--all`) puts back the `WebSearch` / `WebFetch`
  allow entries `configure-mcp` removed from `~/.claude.json`,
  `~/.claude/settings.json` and other projects' `.claude/settings.local.json`.
  A file that is gone is skipped with a warning. One that can't be read or
  parsed makes `reset` exit 1 and is retried by the next `reset`, which also
  runs when the Keenable entry is already gone.
- New `configure-mcp --keep-builtin-tools`: adds Keenable without turning off
  the built-in search tools (Claude Code's `WebSearch` / `WebFetch`,
  OpenCode's `websearch`) and without touching any allow list. Status mode and
  `doctor` then report the tools as kept by choice, not as an issue
  (`doctor --json` adds `"builtin_tools_kept": true` to that client), and
  `reset` leaves any deny you set yourself.
- **Breaking:** run inside Claude Code (`CLAUDECODE=1`), a `configure-mcp` or
  `reset` run that changes Claude Code's own tool permissions needs `--yes` on
  the command line or an answer at the prompt: `KEENABLE_YES` and "Proceed and
  don't ask again" don't count for it, so a script there that relied on them
  now exits 1 instead of 0. A run that changes no permission (Claude Code
  already set up, or a `reset` after `--keep-builtin-tools`) is not affected.
- `reset --claude-code` lists the permission changes it will make (denies it
  removes, allow entries it puts back, by file) before it asks, and under
  `--yes` too. Without
  a terminal, the refusal's hint says to confirm the changes with the user
  first.
- **Breaking:** `configure-mcp` exits 1 ("Some clients could not be
  configured") when it can't read or write `~/.claude/settings.json` or a project
  `.claude/settings.local.json` it listed. A project file that can't be read
  or parsed is named in the list, left alone, and also makes it exit 1, since
  it may still allow a built-in tool. Before, it printed "Configuration complete"
  and exited 0 while the built-in tools stayed on, so a script that ignored
  that now sees exit 1.

- **Breaking:** `KEENABLE_YES` no longer approves `keenable monitors delete`;
  only `--yes` on the command line does. A variable set once for CI or for
  `configure-mcp` could otherwise delete monitors and their results for
  good, without the delete command showing it. The refusal without a
  terminal now has `code: confirmation_required` (exit 1 as before), names
  the monitor (`"EU AI Act enforcement" (mon_123)`), and its hint says to
  confirm with the user before rerunning with `--yes`. The prompt names the
  monitor too.

- `keenable config` shows `skip_setup_confirmation`, the setting "Proceed and
  don't ask again" saves at the `configure-mcp` prompt, and
  `keenable config unset skip_setup_confirmation` turns the question back on
  (`config set skip_setup_confirmation true|false` works too). Before, it was
  an unknown key. Picking "don't ask again" now prints how to undo it.

## 0.11.0 - 2026-11-30

- `keenable completion <bash|zsh|fish|powershell|elvish>` prints a shell
  completion script, so Tab completes subcommands and flags. `keenable
  completion --help` shows how to install it for each shell.
- `keenable docs [TOPIC] [CODE]` opens the docs page for a topic, such as
  `keenable docs fetch` or `keenable docs errors invalid_api_key`. With
  `--print`, or when stdout is piped, it prints only the URL. An unknown topic
  exits 2 and lists the topics.
- New `keenable doctor`: checks the setup in one run and reports each check
  as ok, warn or fail, with the fix: the CLI version (and whether a newer one
  is out), `KEENABLE_API_URL`, `SSL_CERT_FILE` / `SSL_CERT_DIR`, the proxy in
  use, whether the API answers (keyless `GET /v1/billing`), the API key
  (`GET /v1/auth/user`), the background daemon, and the MCP setup of each
  detected AI client. `--json` prints `{"ok": bool, "checks": [...]}` on
  stdout. Exits 1 when a check fails. It changes nothing: no config (not
  even the update-check cache) is written, and the daemon is neither started
  nor stopped.
- `keenable configure-mcp --verify` runs one search against
  `https://api.keenable.ai` after configuring, with the key the clients get,
  and prints `Verify: search ok (87 ms)`; a failed search makes
  `configure-mcp` exit 1. On its own, `--verify` checks without configuring,
  with each key the configured clients hold (`Verify (Cursor): search ok`),
  so a revoked key in any client fails it. A client whose entry points at
  another server, or whose config can't be read, fails it without its key
  being sent.
- The `X-API-Key` header in client MCP configs is found whatever its case
  (`x-api-key`), by `configure-mcp`, `reset`, `logout` and `doctor`.
- `configure-mcp` (and `doctor`) report a keyed client entry whose MCP URL
  is not the one `configure-mcp` writes, or that has none ("Points at an
  older endpoint"); before, only keyless entries were checked.
- A Codex `config.toml` that doesn't parse is reported with the line and
  the parser's message, without quoting the line itself (it may hold the
  API key).
- Release archives include man pages (`man/man1/keenable.1` and one page per
  subcommand, such as `keenable-search.1`), generated from the same
  definitions as `--help`: `man -M "$PWD/man" keenable` in an unpacked archive.

## 0.10.0 - 2026-11-30

- `-p` prints the organization's balance in dollars, exactly as the API
  sends it: `Balance left: $399.996 (https://keenable.ai/console)`, from the
  response's `usage.balance`. Servers that send no balance still get
  `Credits left: N`. Ready for the API's new usage object (one `usage` per
  fetch call, string amounts, no `credits_remaining`): a single-URL `fetch`
  then adds the call's `usage` to the page it prints (YAML, `--json` and
  `-p`), and a fetch of several URLs shows the call's balance.
- `keenable login --non-interactive` and `keenable login --complete
  <DEVICE_CODE>` log an agent in in two steps: the first prints the sign-in
  link, the code and the next command (`next_step`, with the poll interval
  and the code's expiry) as one line of JSON and exits; the second waits for
  the approval, saves the key and prints `{"ok":true}` with the new key's
  `org_id`, `key_id` and `label`. The device code is only in `next_step`,
  never on stderr; `--complete -` reads it from stdin, out of the process
  list. Failures are a JSON error on
  stdout, with the same exit codes as search and fetch; a code that is still
  valid (network error, login service failing) exits 7 or 9, not 1. Plain
  `keenable login` is unchanged, and points at the two-step flow on stderr
  when stdin isn't a terminal.
- `KEENABLE_YES=1` (also `true`, `yes`, `on`, in any case) acts as `--yes` for
  `configure-mcp`, `reset` and `monitors delete`, and
  `KEENABLE_NON_INTERACTIVE=1` makes a plain `keenable login` run as
  `keenable login --non-interactive`. Unset, empty, `0`, `false`, `no` and
  `off` change nothing; any other value is ignored with a `warning: …` line
  on stderr. Like `--yes`, the variable applies in a terminal too. Without a
  terminal, `configure-mcp` and `reset` still refuse unless `--yes` or
  `KEENABLE_YES` is set (or, for `configure-mcp`, "Proceed and don't ask
  again" was chosen earlier); their hint now names both.

## 0.9.0 - 2026-11-29

- New `keenable status`: the account, key and balance the CLI uses, at a
  glance. Shows where the key comes from (`--api-key`, `KEENABLE_API_KEY` or
  the saved key, masked as `keen_…wxyz`), the user and organization
  (`GET /v1/auth/user`), the balance (`GET /v1/billing`), the API address and
  the search mode set in `keenable config` (a forced mode says it wins over
  `--mode`). The report goes to stdout; `--json` prints it as one line of
  JSON. Without a key it says so and exits 0, naming any other API address
  that has a saved key; a rejected key exits 3, a network failure 7.
- Rate-limit and out-of-credits errors say what to do next. A wait of a
  minute or more reads as minutes and hours, with the exact seconds after it:
  `Retry after 10m 22s (622s)`, `Retry after 1h 2m (3720s)` (under a minute
  it stays `Retry after 2s`; YAML `retry_after` stays the raw seconds). The
  one-line `error: …` summary on stderr of a `429` now ends with that retry
  time. Out of credits (exit 5) and a keyless `429` add a `billing_url` key
  after `hint` in the YAML/JSON error object: the API's `billing_url` when it
  sends one, else https://keenable.ai/console; the out-of-credits hint names
  the same URL. With `-p`, out of credits also prints `Add credits: <url>`.
- **Breaking:** the keyless `429` hint now reads
  ``Retry after …, or run `keenable login` for a higher limit.`` (was
  ``… to authenticate and increase your limits.``), and `Retry later, …` when
  the API sent no time. A script that matched the old wording should read
  the error's `code` (`public_rate_limit_hourly`) and `retry_after` instead.
- `keenable update --check` shows the current and latest version, how this
  binary was installed (`installer`, `homebrew` or `other`) and the command
  that updates it, without installing anything. `--json` prints the same as
  one line of JSON on stdout. It exits 0 whether or not an update exists, and
  7 when the latest version can't be fetched from GitHub.
- Network hints name the host the CLI actually called: with
  `KEENABLE_API_URL` set, "Couldn't connect to …" and "add … to NO_PROXY" name
  that host instead of `api.keenable.ai` (#176).
- **Breaking:** `keenable search` with an empty (or whitespace-only) query,
  and `keenable fetch` with an argument or stdin line that is not an absolute
  `http(s)` URL, are usage errors (exit 2, message on stderr, nothing on
  stdout) before any request, instead of a round trip that the server rejects
  with exit 8 and a YAML error on stdout. `example.com/page` gets a
  `did you mean https://example.com/page?` hint (#177).
- `keenable search --mode X` warns on stderr when `forced_search_mode` (from
  `keenable config`) overrides it with a different mode: `warning: --mode X
  ignored: forced_search_mode is Y (keenable config unset forced_search_mode)`.
  stdout, the mode sent and the exit code are unchanged (#178).

## 0.8.0 - 2026-11-29

- `keenable fetch --live` is back as a deprecated alias of `--max-age-hours 0`.
  It prints a warning on stderr; `--live` with `--max-age-hours` exits 2 (#148).
- **Breaking:** an invalid `keenable search --mode` exits 2 (a usage error)
  instead of 1, and `--help` lists the values (#148).
- `keenable search -` reads the query from stdin, and a `-` among the
  `keenable fetch` URLs is replaced by the URLs read from stdin, one per line
  (blank lines and `#` comments skipped). Empty input, more than 20 URLs in
  total, `-` twice, more than 1 MiB of input, or `-` with a terminal on stdin
  is a usage error (exit 2).
- **Breaking:** `keenable search -` reads stdin instead of searching for `-`
  (to search for `-`, pipe it in: `echo - | keenable search -`).
- `--fields <a,b,...>` and `--jq <EXPR>` on `keenable search`, `fetch` and
  `monitors` (like `gh --json fields` / `--jq`), both implying `--json`.
  `--fields` keeps only the named keys in each result (search results, each
  fetched page, each monitor, result, run or delivery of a list, or the one
  object `get`, `create` and the like return); other top-level keys stay, and a
  field no result has prints `warning: field "x" is not in any result` on
  stderr. `--jq` runs a jq filter (the built-in jaq interpreter, no `jq` needed)
  over the JSON and prints each value on its own line, strings without quotes.
  A filter that does not compile, an empty field name, or either flag with `-p`
  is a usage error (exit 2) before any request; a jq error at run time exits 1.
  Errors print the usual JSON error object, unfiltered. In a multi-URL fetch,
  `--fields` keeps a failed `{url, error}` entry whole and `--jq` sees it
  whole; when every URL failed, both flags are ignored. With either flag, a
  one-time webhook secret also goes to stderr. A jq filter cannot import
  files (exit 2).
- `--json` on `keenable search`, `fetch` and `monitors` prints compact
  one-line JSON on stdout instead of YAML: the same fields, and for errors the
  same keys as the YAML error object. It can't be combined with `-p` (exit 2).
- **Breaking:** with `-p`, the results (search results, fetched pages,
  monitor views) now go to stdout, so `keenable search "q" -p > out.txt` keeps
  them. The header, warnings, hints, errors and the update notice stay on
  stderr. Styling on stdout only when it is a terminal and `NO_COLOR` is unset or
  empty (as no-color.org defines it).

## 0.7.2 - 2026-11-29

- The update notice links to the latest release's notes
  (`Latest release notes: https://github.com/keenableai/keenable-cli/releases/latest`).

## 0.7.1 - 2026-11-28

- `keenable search --moderation <moderate|strict>` removes results a safety
  model judges unsafe at that level (#144).
- Search responses can carry `warnings` (deprecated request parameters). YAML
  output passes them through, and each also goes to stderr as a
  `warning: …` line (#144).
- `keenable fetch --max-age-hours -1` reads only Keenable's stored copy, of
  any age, and never the live page. Without a key, fetch now takes any
  `--max-age-hours`, not just `0` (#145).
- **Breaking:** `keenable config` exits 2 (a usage error) instead of 1 for an
  unknown key or a value that isn't allowed.
- The CLI is now MIT licensed. `--help` links to the docs and the issue
  tracker, and the top-level help shows `fetch` and `monitors`.

## 0.6.1 - 2026-11-23

- **Breaking:** `keenable fetch --live` is removed. Use `--max-age-hours 0`
  (#132).
- `keenable fetch` takes 1 to 20 URLs in one call, plus `--schema`,
  `--links`, `--images` and `--max-age-hours` (0 to 720). With several URLs,
  YAML prints `results` with one page or `{url, error}` per URL (#132).
- **Breaking:** `keenable monitors pages` is now `keenable monitors results`
  (#131).
- Keyless fetch uses `POST /v1/fetch/public` (#138).
- `--exclude-domain` accepts public suffixes such as `.gov` (#135).

## 0.6.0 - 2026-11-18

- `keenable monitors`: create, list, update, pause, resume, delete and trigger
  monitors, and read their runs, results and webhook deliveries (#124).
- `keenable search --objective` says what a search is for; it is used in
  ranking (#122).
- An empty `--api-key` value is an error (exit 1) instead of a silent fallback
  to the saved key or an anonymous request. An empty `KEENABLE_API_KEY` is
  ignored with a warning (#121).

## 0.5.1 - 2026-11-13

- **Breaking:** `search` and `fetch` exit with a code for each kind of failure
  (3 auth, 4 rate limited, 5 out of credits, 6 page failed, 7 network,
  8 invalid request, 9 server error) instead of always 1. Scripts that check
  for any non-zero code keep working (#107).
- In YAML mode, errors also print a one-line `error: …` summary on stderr
  (#107).
- `-p` shows `Credits left: N` when the API reports it (#107).
- Security and crash fixes (#111).

## 0.4.0 - 2026-11-11

- `keenable search --exclude-domain` (#89).
- `configure-mcp --devin` and `reset --devin` for Devin Desktop (#104).

## 0.3.0 - 2026-11-09

- The CLI trusts the OS certificate store and `SSL_CERT_FILE` /
  `SSL_CERT_DIR`, and the new `-v` / `--verbose` flag shows the proxy,
  trusted CAs and the full error chain (#98).
- Errors show the API's `type`, `code`, `fix` and `docs_url` (#93).
- Device login polls with the RFC 8628 grant and backs off on `slow_down`
  (#92).

Older releases: see the
[GitHub releases](https://github.com/keenableai/keenable-cli/releases).
