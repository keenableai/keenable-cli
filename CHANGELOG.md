# Changelog

User-facing changes to the Keenable CLI. Each release's section is also its
[GitHub release notes](https://github.com/keenableai/keenable-cli/releases).
**Breaking** marks a change that can break a script written for the previous
version.

Add your change under "Unreleased" in the same PR. The release workflow turns
that heading into the version number.

## Unreleased

- The npm package installs current versions of the libraries that download the binary, so
  `npm install @keenable/cli` no longer reports vulnerabilities.
- **Breaking:** `keenable fetch --live` is removed. It was a deprecated alias of
  `--max-age-hours 0`, with a warning since 0.8.0: use `--max-age-hours 0`. `--live` now exits 2
  with an error that names the replacement, and sends nothing. `keenable monitors create --live`
  and `update --live` are unchanged. Scripts that need the old flag can stay on 0.15.1.
- `npm install -g keenable-cli` works too: it is an alias that installs `@keenable/cli`. For such an
  install, `keenable update` and `keenable update --check` now name `npm install -g
  keenable-cli@latest`; the `@keenable/cli` command they named fails there.
- **Breaking:** `keenable fetch` without a key exits 3 instead of 2 when the call needs one
  (several URLs, `--schema`, `--links` or `--images`), and the error has
  `type: authentication_error`, as `keenable monitors` does. Exit 2 now means the arguments
  themselves are wrong, so a script can tell "log in" from "fix the command".
- `keenable login` prints the link and the code before it opens the browser, and doesn't wait for
  the browser opener. Before, an `xdg-open` that blocked left you with `Requested device code` and
  nothing to act on.
- `keenable setup skills` copies a skill file you edited to `~/.keenable/skill-backups/` before an
  update overwrites or deletes it, and says so in the plan. Skills installed by 0.15.1 or earlier
  have no record of the original text, so their first update backs up every file it changes.
- `keenable login --complete` with a refused code gives the CLI command to run as its `fix`, not
  `POST /v1/auth/agent/code`.
- The installer one-liner fails (a nonzero exit code) when `curl` is missing or the download fails. Before, `sh` ran on
  empty input and exited 0, so a CI step looked fine. The new line is
  `sh -c 's=$(curl …) && printf %s "$s" | sh'`: copy it from the README into your scripts.
- Homebrew on Linux installs the static (musl) build, so it runs on systems with a glibc older
  than 2.34, such as Ubuntu 20.04. On macOS and Linux, Homebrew also installs the man pages where
  `man keenable` finds them, no longer in `$(brew --prefix)/share/keenable-cli/man`, and the
  completions for bash, zsh and fish.
- `--help` names Grok Build (formerly Cursor) for `--cursor`, and `keenable login --help` shows
  only the stdin form of `--api-key`.
- **Breaking:** Cursor is called Grok Build, its name since November 2026, in everything the CLI
  prints: `configure-mcp`, `reset`, `setup skills` and `doctor`, `clients[].name` in
  `keenable doctor --json` included. `clients[].flag` is still `cursor`: match on that in scripts.
  The `--cursor` flag, `--agent cursor` and the files it writes (`~/.cursor`) are unchanged.
- **Breaking:** `keenable configure-mcp --cursor` (or any client you name) configures the client even
  when it isn't found, with a warning, and exits 0. Before, it was skipped as "not installed": exit 1
  when it was the only one, exit 0 next to another client or `--all`.
- `keenable configure-mcp` finds a client that is installed but hasn't run yet, by its command or
  app; before, it looked only for the client's config folder. The status view says "Not found"
  instead of "Not installed". It also warns when `CLAUDE_CONFIG_DIR`, `CODEX_HOME` or
  `XDG_CONFIG_HOME` makes a client read another config than the one it writes, and then leaves the
  client's built-in search tools as they are.
- `keenable configure-mcp` says plainly, in the plan and at the end, that Claude Code's built-in
  WebSearch and WebFetch (OpenCode's websearch) are turned off, and how to have both.
- `keenable reset` no longer turns the built-in tools back on when you had turned them all off
  yourself before the first `configure-mcp`.

## 0.15.1 - 2026-12-29

- The CLI is on npm: `npm install -g @keenable/cli`, or `npx @keenable/cli search "query"` without
  installing. The package downloads the same binary as the installer scripts from the GitHub release.
  `keenable update --check` reports such an install as `npm` (a new `install_method` value) with
  `npm install -g @keenable/cli@latest` as its update command (without `-g` in a project), and
  `keenable update` points there.
- The npm package no longer fails to install on Windows from PowerShell 7 or when the temp
  folder's path has a space, exits 0 when the CLI is killed, or prints the arguments, `--api-key`
  included, when the CLI can't start. The package of 0.15.0 does all of these.

## 0.15.0 - 2026-12-28

- **Breaking:** `keenable login --api-key <KEY>` (the key as an argument) is refused: it prints
  an error that names the stdin form, exits 2, sends nothing and saves nothing. A key given as
  an argument is visible to other users of the machine while the command runs and stays in the
  shell history. Give the key on stdin: `printenv KEENABLE_API_KEY | keenable login --api-key -`
  (at a terminal, `keenable login --api-key -` asks for it without showing it). `--api-key -`
  and plain `keenable login` are unchanged, and so is `--api-key <KEY>` on `search`, `fetch`,
  `status`, `doctor` and the other commands. A blank value (`--api-key ""`) is still exit 1.

## 0.14.1 - 2026-12-21

- **Breaking:** `--fields` with a name no result has (a typo such as `--fields titel`) now fails:
  the output is still printed, then `error: field "x" is not in any result` goes to stderr and
  the exit code is 2. Before, it was a `warning:` and exit 0, so a script with a typo silently
  got empty objects. A list with no items (no results) is still exit 0. The call has already
  run (`monitors create` has created the monitor): don't rerun a command that changes something.
  With `--jq` too, a filter error the typo causes prints both errors and exits 2.
- `keenable search` and `keenable fetch`: a network error seen through the background daemon
  stops only that API base's daemon. Before, it stopped every daemon, including those for other
  `KEENABLE_API_URL` bases.
- `keenable docs errors <CODE>` takes only a code shaped like the catalog's (a letter first,
  then letters and digits joined by single underscores, such as `invalid_api_key`). Input such
  as `___`, `9` or `_x_` is a usage error (exit 2) instead of a link to `#---`.
- Release checksum files (`*.sha256`, `sha256.sum`) end in a single newline, so BusyBox
  `sha256sum -c` (Alpine) accepts them. The hashes are unchanged.

- `keenable configure-mcp --cursor` writes the Keenable entry without `"type": "streamable-http"`
  (a `url` alone), since cursor-agent ignores an entry with that type and loads no
  Keenable server. `keenable configure-mcp` and `keenable doctor` now report an entry whose
  `type` the client doesn't load as an issue (`Transport type "streamable-http" is not one
  Cursor loads. Run `keenable configure-mcp --cursor` to update it`), so a Cursor entry
  written by an older CLI no longer shows as healthy. A Cursor entry with no `type` or
  `"type": "http"` is fine, and so is a Claude Code entry with `"type": "streamable-http"` (Claude
  Code reads it as `http`). An unknown `type` is reported as `invalid`, never quoted. The repair
  command keeps a recorded `--keep-builtin-tools` (`keenable configure-mcp --claude-code
  --keep-builtin-tools`), in status mode and in `doctor`'s fix, so following it doesn't turn the
  built-in search tools off.
- For Cursor, `keenable configure-mcp` (status and configure mode) and `keenable doctor` report
  another server's entry with a `type` cursor-agent rejects (it takes `stdio` for a `command`
  entry and `http` or `sse` for a `url` entry): cursor-agent drops the whole `~/.cursor/mcp.json`
  when any entry has one, so Keenable doesn't load either. It is reported before Keenable is
  configured too. The message names the entry and says what to set its `"type"` to: `"http"` for
  a `streamable-http` url entry, `"http"` or `"sse"` for any other url entry, `"stdio"` for a
  command entry (the rejected value is never printed). configure-mcp never rewrites another
  server's entry, and when that edit is the only issue, `doctor`'s fix names it instead of
  `configure-mcp`. A duplicate Keenable entry, which configure removes, is not reported this way.
- `keenable configure-mcp` (status mode) and `keenable doctor` suggest `configure-mcp --all` only
  when no detected client keeps its built-in tools (`--keep-builtin-tools`), since `--all`
  reconfigures every detected client and would turn them off; otherwise they name one command per
  client that needs work, each on a line of its own. Neither suggests a configure command for a
  client whose only issues are ones configure doesn't change (another server's Cursor entry,
  another search MCP).
- `keenable feedback --search`, `--fetch` or `--session` with an id Keenable doesn't have
  (404 `feedback_target_not_found`) shows the API's `fix` as its `hint`. Before, the hint
  pointed at `keenable monitors list` / `deliveries`, which only helps for `--monitor` and
  `--delivery`.
- `keenable setup skills --help` lists the `keenable-monitors` skill it installs.
- **Security:** `keenable configure-mcp` strips control characters from the MCP entry names it
  prints (`Duplicate entries`, `Other search MCPs found`, `Removed duplicate entries`). An entry
  name in a client's config could carry terminal escape sequences; `keenable doctor` already
  stripped them.

## 0.14.0 - 2026-12-20

- **Security:** the two-step agent login no longer puts the device code on a command line.
  `keenable login --non-interactive` saves the code in `~/.keenable/pending-login.json` (mode
  0600) and prints a `next_step` without it: `["keenable","login","--complete","--attempt",…,
  "--interval",…,"--expires-at",…]`. `keenable login --complete` reads the code from that file
  and removes the file when the code is spent, expired or denied. `--attempt` names the login:
  the `next_step` of a login that a newer `--non-interactive` replaced fails with exit 1. Before, the code was an argument of
  `next_step`, where every user of the machine could read it in the process list while the
  command waited for the approval. Run `next_step` as printed, as before. `--complete -`
  (stdin) is unchanged. `--complete <DEVICE_CODE>` still works and prints a warning; a code
  that starts with `-` now needs the form `--complete=<DEVICE_CODE>`. `keenable logout` also
  removes a saved code.

- Fixes to the saved two-step login: a code refused by another API address
  (`KEENABLE_API_URL`) no longer removes the login saved for the first one; a
  `pending-login.json` that can't be read is never removed by another login's cleanup;
  `--attempt` with a device code from the caller (`--complete -` or `--complete <DEVICE_CODE>`)
  is refused with exit 1 before any request; and a wait that a caller's own `--expires-at` ended
  early says so and points back at `next_step`, not at a new code.

- `keenable login --api-key <KEY>` warns that a key given as an argument is visible to other
  users of the machine and stays in the shell history, and shows the stdin form
  (`printenv KEENABLE_API_KEY | keenable login --api-key -`). The key is saved as before.

- New `keenable feedback`: tell Keenable whether a search, fetch, agent session, monitor or
  delivery helped (`POST /v1/feedback`). Name one target (`--search`, `--fetch`, `--session`,
  `--monitor` or `--delivery` with its id) and `--positive` or `--negative`; `--result ID:+` /
  `ID:-` (repeatable) labels single results by their id, and `--comment` says what went wrong.
  It prints the feedback id (`id: fbk_…`), works with or without an API key, and takes
  `--json`, `--fields`, `--jq` and `-p` like search. A malformed `--result` is exit 2; the API
  checks everything else. `keenable docs feedback` opens its page, and the `keenable` skill
  mentions it.

- `keenable fetch -p` and `keenable search -p` suggest feedback at the point of failure: when a
  page fails because of the page or Keenable's fetching (`page_not_found`, any `target_…` code,
  `content_not_extracted`, `not_stored`), or a search finds nothing, a hint on stderr gives the
  `keenable feedback … --negative` command for it, with the result id for a page of a batch. Only
  when the response carried an `id`; YAML and JSON output are unchanged.

- `keenable search` and `keenable fetch` show the call's `id` (the id `keenable feedback`
  takes) when the API sends one: a single-URL fetch, keyed or keyless, now keeps it on the printed
  page in YAML and JSON (`--jq .id`), and `-p` prints `id: …` on stderr under the results of a
  search or fetch. Each search result and each page of a multi-URL fetch carries its own `id`
  (`<call id>.<n>`, the id `--result` takes) when the API sends one: passed through in YAML and
  JSON, and printed by `-p` under each search result and on each `[i/n]` page label. A
  single-URL fetch prints the call's `id` in place of its one page's.

- `keenable search` and `keenable fetch` take `--client-model <ID>`: the exact id of the model
  making the call, such as `claude-opus-5-5`. It is sent as the `X-Keenable-Client-Model` header,
  is also read from `KEENABLE_CLIENT_MODEL` (the flag wins), and is used for analytics only. A
  value that can't be a model id (spaces, over 100 characters) is exit 2; the API ignores a
  placeholder such as `unknown` and still answers. An unusable `KEENABLE_CLIENT_MODEL` is ignored with a
  warning. The `keenable-search` and `keenable-fetch` skills mention it.

## 0.13.1 - 2026-12-12

- `keenable search --objective`: the `--help` text, the README and the agent
  skills (keenable, keenable-search, keenable-research, keenable-docs-lookup)
  now carry the standard objective description ("Strongly encouraged: always
  fill this in. ...") that the Keenable MCP server and SDK tools use, and their
  search examples pass `--objective`. The old text said to use it for
  multi-step or ambiguous searches only, and few CLI searches carried one. No
  change to the flag or the request.
- The `keenable-monitors` skill now carries the Live Monitors steps of the docs
  (https://docs.keenable.ai/monitors-setup.md) for the CLI route: reuse by name,
  pick delivery, create once, prove a delivery arrived. Run `keenable setup
  skills` again to get it.
- **Breaking:** the hidden `keenable monitors-v1` command is removed. Use
  `keenable monitors` (Live Monitors v2). Existing v1 monitors stay reachable
  through the REST API at `/v1/monitors` until it is retired. The hints for
  removed v1 commands and flags now point there instead of at `monitors-v1`.
- `keenable monitors create|update --webhook ... -p` prints the one-time
  `webhook.secret` on stderr too, so it isn't lost when stdout is discarded.
- `keenable monitors get` (or any command) on a deleted monitor now hints
  `keenable monitors restore <ID>` and `keenable monitors list --status
  deleted`, instead of the API's REST call.
- **Breaking:** a `keenable monitors` command on a monitor that isn't there
  (exit 8, `not_found`) now hints `keenable monitors list` and `keenable
  monitors restore <ID>`. The YAML/JSON `fix` the API sends for it ("Nothing
  was found for this request: read "message", correct it and retry.") is
  replaced by that same text (for a deleted monitor, the restore hint); no
  `fix` is added when the API sent none. A
  script that matched the old `fix` should read `code: not_found` instead. `restore` points at `keenable monitors list
  --status deleted`, and `delivery-page` at `keenable monitors deliveries
  <ID>`.
- `keenable monitors create --help` leads with a Live Monitor (`--live`).
- `keenable monitors list -p` prints the command for the next page, with
  the same filters and `--cursor=<next_cursor>`, on a line of its own when
  there are more pages. When `--api-key`, `KEENABLE_API_KEY`,
  `KEENABLE_API_URL` or `KEENABLE_HOME` picked the account, or a value would
  need quoting, it prints `--cursor=<next_cursor>` to put in place of the
  current one. YAML and JSON output are unchanged.

## 0.13.0 - 2026-12-09

- **Breaking:** `keenable monitors` now calls Live Monitors v2 (`/v2/monitors`).
  Commands: `create`, `list`, `get`, `update`, `pause`, `resume`, `trigger`,
  `deliveries` (the deliveries and their `results`, `--after` to read on),
  `delivery-page` (more results of one delivery, with `--cursor`),
  `delete` (restorable for 30 days) and the new `restore`; `results`, `runs`,
  `run` and `stats` are gone (the v1 commands stay under the hidden
  `keenable monitors-v1`). Flags: `--query` (or the topic), `--name`,
  `--objective`, `--exclude-domain`, `--moderation`,
  `--max-results N|unlimited`, `--min-importance regular|notable|major`,
  `--deduplicate true|false`, `--interval` (one unit, from `5m`) or `--cron`
  with `--timezone`, `--webhook` with `--event`,
  `--webhook-header "Name: value"` and `--webhook-header-env HEADER=VARIABLE`,
  `--metadata`, `--idempotency-key`; `list` takes `--status`
  (`active`, `paused` or `deleted`), `--name`, `--metadata`, `--limit` and
  `--cursor`. `--every`, `--once`, `--include-domain` and `--text` are gone.
  A removed command or flag exits 2 with its v2 replacement and the
  `keenable monitors-v1` command, such as
  `--every was a v1 flag …: use --interval`.
- **Breaking:** an error response whose body names no error, such as a proxy's or
  gateway's HTML page, now reads `Request failed (HTTP 502 Bad Gateway)` instead of
  `Request failed` in `error`. A script that matched the exact text should check the
  exit code (9 for a server error) or the new `status` instead.
- `keenable monitors create` and `update` take `--live` (`"schedule": "live"`: each result
  as soon as it is found). Without a schedule flag, `create` gets the API's default, a
  delivery every 10 minutes. `update --no-schedule` sends `"live"` too, with a deprecation
  warning: use `--live`.
- `keenable monitors create` and `update` take `--snippet-max-length` (180 to 10000, or
  `default`).
- `keenable setup skills` includes `keenable-monitors`, a skill for watching topics and
  reading Live Monitors deliveries.
- Error objects (YAML and `--json`) of `search`, `fetch`, `monitors` and the agent
  login steps end with `status`, the HTTP status code of the failed request. A network
  error, or a refusal before any request (such as `monitors` without a key), has no
  `status`. New keys go after the existing ones, so scripts that read the
  other keys are unaffected.
- Bodyless monitor trigger and restore requests send an explicit zero content length.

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
