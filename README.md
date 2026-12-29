# Keenable CLI

[![Latest release](https://img.shields.io/github/v/release/keenableai/keenable-cli)](https://github.com/keenableai/keenable-cli/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

Web search, page fetch and monitors for AI agents, from your terminal or over MCP.

[Keenable](https://keenable.ai) is a web search engine built for AI agents: fresh results with URLs to cite, and any page as clean markdown. The CLI lets you and your agents:

- **search** the web and **fetch** pages, with no account needed to start,
- add Keenable search to Claude Code, Cursor, Codex and other clients with one command (`configure-mcp`),
- run **monitors** that watch the web for news about a topic.

## Quick start

```bash
brew install keenableai/tap/keenable-cli          # or another way below
keenable search "rust async patterns" -p          # search the web, no login needed
keenable fetch https://docs.keenable.ai/cli -p    # read a page as clean markdown
keenable configure-mcp --all                      # add Keenable to Claude Code, Cursor, Codex...
```

`configure-mcp --all` also turns off the built-in search tools in Claude Code
(`WebSearch` / `WebFetch`) and OpenCode, so agents use Keenable. Add
`--keep-builtin-tools` to leave them on. It lists every change and asks before
making it, unless `--yes`, `KEENABLE_YES` or an earlier "don't ask again" skips
the question (see [MCP setup](#mcp-setup)).

**CLI or MCP?** Use the CLI when you or a script start the work: research from
a terminal, a cron job, a pipeline. Use the [MCP server](https://github.com/keenableai/keenable-mcp)
when an agent needs web tools during a conversation or coding task;
`keenable configure-mcp --all` sets it up for every client it finds, and
`keenable configure-mcp` on its own shows which clients have it. To have a coding
agent call the CLI itself, install the agent skills with `keenable setup skills`
(or `npx skills add keenableai/keenable-cli`).

Output is YAML by default, so agents and scripts can read it, and readable with `-p`. `--json` prints the same data as compact one-line JSON, and `-p` prints its results on stdout (so `-p > file` keeps them), with the header, warnings, hints and errors on stderr. Full reference: **[docs.keenable.ai/cli](https://docs.keenable.ai/cli)**.

**Keenable** is web search for AI agents: Search returns ranked web pages with
excerpts and URLs to cite, and Fetch returns any page as clean markdown. Both
work without an account or API key. Use the
[SDKs](https://github.com/keenableai/keenable-sdk) in application code, the
[MCP server](https://github.com/keenableai/keenable-mcp) to give an agent tools,
and this CLI from a terminal or to set up MCP in your coding agents. **For
agents:** every docs page is listed in
[docs.keenable.ai/llms.txt](https://docs.keenable.ai/llms.txt).

### More commands

```bash
# Search the web (works without login)
keenable search "rust async patterns" -p

# Login for higher rate limits
keenable login

# Check which account, key and balance the CLI uses
keenable status

# Check the whole setup: network, key, daemon, MCP clients
keenable doctor

# Configure MCP for your AI clients (Claude Code, Cursor, etc.)
keenable configure-mcp --all

# Or teach your coding agents to use the CLI: install the agent skills
keenable setup skills
```

What a search returns (YAML, the default):

```console
$ keenable search "rust async patterns" --max-results 2
query: rust async patterns
mode: pro
results:
- title: Applying Concurrency with Async - The Rust Programming Language
  url: https://doc.rust-lang.org/book/ch17-02-concurrency-with-async.html
  acquired_at: 2026-11-25T00:07:20Z
  snippet: |-
    The first operation we tackled in the "Creating a New Thread with spawn" section in Chapter 16 was counting up …
- title: async/await - Asynchronous Programming in Rust
  url: https://rust-lang.github.io/async-book/03_async_await/01_chapter.html
  …
```

> This README follows `main`. `keenable <command> --help` always shows what your installed version takes; `keenable update --check` shows the newest version and the update command for how you installed it (see [Updating](#updating)).

**Contributions welcome.** Found a bug or missing a flag? [Open an issue](https://github.com/keenableai/keenable-cli/issues/new/choose). Want to fix it yourself? Pull requests are welcome; [good first issues](https://github.com/keenableai/keenable-cli/issues?q=is%3Aopen+label%3A%22good+first+issue%22) are a place to start, and [CONTRIBUTING.md](CONTRIBUTING.md) has the setup. Follow [@KeenableAI on X](https://x.com/KeenableAI) for releases and news.

## Installation

**Homebrew (macOS + Linux):**

```bash
brew install keenableai/tap/keenable-cli
```

**npm (macOS, Linux, Windows; needs Node.js):**

```bash
npm install -g @keenable/cli
```

Or run it without installing: `npx @keenable/cli search "rust async patterns" -p`. The package downloads the binary for your platform from the GitHub release, on install or, when npm blocks install scripts, on the first run. (`npm install keenable` is the TypeScript SDK, not the CLI.)

**Shell (macOS + Linux):**

```bash
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/keenableai/keenable-cli/releases/latest/download/keenable-cli-installer.sh | sh
```

**PowerShell (Windows):**

```powershell
irm https://github.com/keenableai/keenable-cli/releases/latest/download/keenable-cli-installer.ps1 | iex
```

**From source:**

```bash
cargo install --git https://github.com/keenableai/keenable-cli
```

### Shell completions

`keenable completion <shell>` prints a completion script for bash, zsh, fish, PowerShell or elvish, so Tab completes subcommands and flags. Load it from your shell's startup file, or save it once:

```bash
eval "$(keenable completion bash)"      # bash: add to ~/.bashrc
source <(keenable completion zsh)       # zsh: add to ~/.zshrc, after compinit
keenable completion fish | source       # fish: add to ~/.config/fish/config.fish
```

Or save it once (bash needs the bash-completion package; for zsh, add `fpath=(~/.zfunc $fpath)` to `~/.zshrc` before `compinit`):

```bash
mkdir -p ~/.local/share/bash-completion/completions && keenable completion bash > ~/.local/share/bash-completion/completions/keenable
mkdir -p ~/.zfunc && keenable completion zsh > ~/.zfunc/_keenable
mkdir -p ~/.config/fish/completions && keenable completion fish > ~/.config/fish/completions/keenable.fish
```

```powershell
keenable completion powershell | Out-String | Invoke-Expression   # PowerShell: add to $PROFILE
```

A saved script lists the commands and flags of the version that wrote it: save it again after updating.

### Man pages

Every archive on the [releases page](https://github.com/keenableai/keenable-cli/releases/latest) includes man pages in `man/man1`: `keenable.1` and one page per subcommand (`keenable-search.1`, `keenable-monitors-create.1`, ...), generated from the same definitions as `--help`. After unpacking an archive:

```bash
man -M "$PWD/man" keenable                    # read them from the unpacked archive
export MANPATH="$PWD/man:$(manpath)"          # or add the folder to MANPATH, then: man keenable-search
sudo cp man/man1/*.1 /usr/local/share/man/man1/   # or install them system-wide
```

Homebrew keeps the archive's man pages in `$(brew --prefix)/share/keenable-cli/man` (read them with `man -M "$(brew --prefix)/share/keenable-cli/man" keenable`). The installer scripts install only the binary.

## Usage

### Search

```bash
keenable search "query"                                    # YAML output (for agents)
keenable search "query" -p                                 # Pretty output (for humans)
keenable search "query" --json                             # Compact one-line JSON (for scripts, e.g. | jq)
keenable search "query" --fields title,url                 # Only these keys of each result, as JSON
keenable search "query" --jq '.results[].url'              # Built-in jq filter: one URL per line
echo "rust async" | keenable search -                      # Read the query from stdin
keenable search "query" --mode realtime                    # Fastest response (pro or realtime; default: pro, deeper retrieval)
keenable search "query" --max-results 25                   # More results (1-50, default 10)
keenable search "AI news" --site techcrunch.com            # Restrict to site
keenable search "query" --exclude-domain spam.com          # Never these domains
keenable search "query" --published-after 2026-01-01       # Date filter
keenable search "query" --acquired-before 2026-05-01       # Date filter
keenable search "query" --snippet-max-length 2000          # Longer snippets (180-10000)
keenable search "query" --query-time 2026-01-01T00:00:00Z  # Point-in-time search
keenable search "query" --session-id agent-run-42          # Group related calls in a session
keenable search "query" --client-model claude-opus-5-5     # Say which model is calling (or KEENABLE_CLIENT_MODEL)
keenable search "query" --objective "Find the tokio docs page on spawn_blocking"   # Say what the search is for (used in ranking)
keenable search "query" --moderation strict                # Remove unsafe results, moderate or strict
KEENABLE_API_KEY="$KEY" keenable search "query"            # Use a specific API key
```

`--objective`: Strongly encouraged: always fill this in. Write 2-3 natural sentences, with no field labels and no line breaks, that cover: the facts, figures, dates or names a useful page would state (only ones you actually know; never guess); task context the query does not state (who, where, when, eligibility, date window); which kinds of sources count or must be excluded; what is already established from earlier steps; and what is still unknown. Do not paste the conversation. At most 1,000 characters. It is sent to Keenable, so keep personal and confidential details out of it. The API ranks results by the query and the objective together.

Works without login (free tier). Log in for higher rate limits.

A query of `-` reads the query from stdin: all of it, trimmed,
with its lines joined by single spaces (to search for `-` itself, pipe it in:
`echo - | keenable search -`).
Empty stdin is a usage error (exit 2), and so is `-` when stdin is a terminal,
so the command never waits for typing.

`--moderation moderate` or `--moderation strict` removes results a safety model
judges unsafe at that level; results are removed, never replaced, so a search
can return fewer results or none. An empty value (`--moderation ""`) is the same
as leaving the flag out. It works in the `pro` and `realtime` modes; the API
rejects it (exit 8) for a URL query fetched as-is. When the API reports a deprecated request parameter, YAML (and JSON) output
carries its `warnings` list and each warning also goes to stderr as a
`warning: …` line; `-p` prints each warning on stderr.

#### Picking fields and filtering with jq

`--fields` and `--jq` work on `search`, `fetch`, `monitors` and `feedback`, and both print JSON:

```bash
keenable search "rust async" --fields title,url                      # {"query":…,"results":[{"title":…,"url":…},…],…}
keenable search "rust async" --jq '.results[].url'                   # One URL per line
keenable search "rust async" --fields title,url --jq '.results[] | "\(.title): \(.url)"'
```

`--fields a,b` (comma-separated, repeatable) keeps only those keys in each
result: each search result, the fetched page (each entry of `results` with
several URLs), each monitor, result, run or delivery of a `monitors` list, or
the one object `monitors get`, `create` and the like print. Other top-level keys
(`query`, `usage`, `next_cursor`, ...) stay. A field that no result has is an
error: the output is still printed, then `error: field "x" is not in any result`
on stderr, and the exit code is 2. A failed `{url, error}`
entry of a multi-URL fetch is kept whole. `--jq` runs a jq filter
with the built-in jaq interpreter (no `jq` install needed) after `--fields`, and
prints each value on its own line: strings without quotes, like `jq -r`,
everything else as compact JSON. A filter that does not compile, an empty
field name, or either flag with `-p` is a usage error (exit 2) before any
request; a jq error at run time exits 1. Errors print the usual JSON error
object, unfiltered. With `--fields` or `--jq`, `monitors create` and `update`
also print the one-time webhook secret on stderr, so it is never lost.

#### Excluding domains

`--exclude-domain` drops results from a block-list of hosts. It is repeatable
and also takes a comma list, so these are equivalent:

```bash
keenable search "security council vote" --exclude-domain blogs.un.org,reddit.com
keenable search "security council vote" --exclude-domain blogs.un.org --exclude-domain reddit.com
```

- Each entry is a host and covers that host and every subdomain
  (`yahoo.com` also excludes `finance.yahoo.com`). At most 1,000 distinct
  entries per request, 2,000 entries as sent, and 2,048 bytes per entry.
- A public suffix with a leading dot excludes every host under it:
  `--exclude-domain .gov` drops `irs.gov`, `www.nasa.gov` and the rest, and
  `*.gov` means the same. The suffix must be on the
  [Public Suffix List](https://publicsuffix.org/) (`.co.uk` works,
  `.example` doesn't), and `.gov` doesn't cover `gov.uk`: write `.gov.uk` for
  that. A bare `gov` or `com` is rejected, so a typo can't drop a whole TLD.
- The server cleans up harmless noise: scheme, a leading `www.`, case, port,
  a trailing `/` or dot, a query string or `#fragment` and surrounding
  whitespace (`https://WWW.UN.org/` becomes `un.org`); international names
  become punycode.
- Anything else is rejected with an `invalid_parameter` error naming the field,
  the entry and the reason, and the command exits 8: paths (`un.org/press`),
  a dot or wildcard on a host that isn't a public suffix (`.un.org`,
  `*.un.org`), a bare suffix (`com`, `co.uk`), IP addresses, `user@host` and
  invalid hosts. Private-suffix hosts such as `github.io` or `blogspot.com`
  are accepted.
- Spaces around comma-separated entries are trimmed. A blank entry, such as
  `--exclude-domain ""` or the trailing piece of `a.com,`, is sent as `""` and
  the server rejects it with `invalid_parameter`. When a script builds the flag
  from a variable that may be empty, omit the flag instead.
- If every result is excluded, the response can be empty. Response warnings
  are printed in YAML and shown above the results with `-p`.

### Fetch

```bash
keenable fetch https://example.com      # Fetch page content
keenable fetch https://example.com -p   # Pretty output
keenable fetch https://example.com --json   # Compact one-line JSON
keenable fetch https://example.com --jq .content   # Just the page text, as plain text
keenable fetch https://a.com https://b.com   # Several pages in one call (1 to 20 URLs, each once)
printf "https://a.com\nhttps://b.com\n" | keenable fetch -   # URLs from stdin, one per line
cat urls.txt | keenable fetch - -p                         # Same, pretty output
keenable fetch https://example.com --max-age-hours 0    # Read the live page
keenable fetch https://example.com --max-age-hours 24   # Re-read the page if the stored copy is older (0 to 720, fractions allowed)
keenable fetch https://example.com --max-age-hours -1   # Stored copy only, of any age, never the live page
keenable fetch https://example.com --prompt "List all pricing tiers"   # LLM extraction instead of the full page
keenable fetch https://example.com --schema @plans.json   # Typed answer in `structured` (JSON Schema inline or @file, root type object)
keenable fetch https://example.com --links 50 --images 5  # Links (1 to 1000) and images (0 to 25) found on the page
keenable fetch https://example.com --max-chars 200000   # Raise the 50000-char content cap
keenable fetch https://example.com --session-id agent-run-42   # Group with related calls in a session
keenable fetch https://example.com --client-model gpt-5.5      # Say which model is calling (analytics only)
```

With a key (`keenable login` or `KEENABLE_API_KEY`), fetch sends one `POST /v1/fetch` for all URLs. The call counts as one request toward the rate limit, and each page is billed at the fetch price. Without a key, fetch sends one `POST /v1/fetch/public` for one URL through the free tier and takes only `--max-chars`, `--prompt` and `--max-age-hours` (0.6.1 and older: only `--max-age-hours 0`); several URLs, `--schema`, `--links` or `--images` stop before any request with `API key required` and exit code 2.

A `-` among the URLs is replaced, in its place, by the URLs read from stdin: one per line, trimmed, with blank lines and lines starting with `#` skipped (`keenable fetch https://a.com -` works). Each URL must be an absolute `http://` or `https://` URL (anything else, from argv or stdin, is a usage error, exit 2, before any request). `-` can appear once, and the total after reading stdin must still be 1 to 20 URLs; anything else, or `-` when stdin is a terminal, is a usage error (exit 2) before any request. Without a key, the one-URL rule applies to the total.

`--live` (removed in 0.6.1) is back as a deprecated alias of `--max-age-hours 0`, so scripts written for 0.6.0 keep working: it prints `warning: --live is deprecated; use --max-age-hours 0` on stderr and is left out of `--help`. Passing both `--live` and `--max-age-hours` is a usage error (exit code 2).

One URL prints the page as before. Several URLs print `results`: one page or `{url, error}` per URL, in the order given; `-p` shows each in turn. A page can also carry `image`, `favicon`, `images`, `links`, `structured`, `answer_error` (why `structured` is missing) and `stale` (an older stored copy, because a fresh read failed). The command fails only when the call fails as a whole or every URL failed; then it exits with the code of the most common page error.

When content is cut at the character cap, it ends with the API's truncation note and the YAML output carries `truncated: true`.

### Monitors

A monitor is a standing search: each newly crawled page that is news about its topic is a result. Results go to your webhook or are read with `deliveries`. `--live` makes a Live Monitor: each result is delivered as soon as it is found. Without a schedule flag a delivery comes every 10 minutes, and `--interval 6h` or `--cron` with `--timezone` set a schedule of your own. Only a delivery with results is paid. Monitors need an API key (`keenable login`). See [Monitors](https://docs.keenable.ai/products/monitors).

```sh
keenable monitors create "OpenSSL CVEs" --live      # Live Monitor: each result as soon as found
keenable monitors create "Semiconductor plant openings" --min-importance notable --max-results 5 --idempotency-key plants
keenable monitors create "Series A rounds in robotics" --objective 'Only rounds over $10M' --exclude-domain example.com
keenable monitors create "CVE in OpenSSL" --live --webhook https://example.com/hook --webhook-header "Authorization: Bearer $TOKEN"
keenable monitors list --status active
keenable monitors list --status active --cursor CURSOR   # the next page, while has_more is true
keenable monitors deliveries mon_123 --after dlv_42 --json
keenable monitors delivery-page mon_123 dlv_42 --cursor CURSOR --json   # more results of one delivery
keenable monitors update mon_123 --cron "0 9 * * 1-5" --timezone Europe/Paris
keenable monitors update mon_123 --max-results 5 --snippet-max-length 300 --live
keenable monitors trigger mon_123
keenable monitors delete mon_123        # asks first; restorable for 30 days
keenable monitors list --status deleted # deleted ones, with deleted_at and restorable_until
keenable monitors restore mon_123
```

Flags map to the `/v2/monitors` body: `--query`, `--objective`, `--exclude-domain` and `--moderation` are `search`; `--interval` / `--cron` + `--timezone` are `schedule`, and `--live` sends `"schedule": "live"` (`--no-schedule` still works on `update` as a deprecated name for `--live`); `--webhook`, `--event` and `--webhook-header` are `webhook` (`--no-webhook` sends `null`); `--max-results unlimited` sends `null` (no limit; the server default is 10); `--snippet-max-length` (180 to 10000) caps each result's snippet, and `default` sends `null` for the server's own length; `--min-importance` is `regular`, `notable` or `major`. Delivery ids are strings such as `dlv_42`: pass the last one you read as `--after`. A deleted monitor shows `status: deleted`, `deleted_at` and `restorable_until`; `list --status deleted` lists them. With `-p`, `list` prints the command for the next page when `has_more` is true (or, when a key, API URL or `KEENABLE_HOME` override is in effect or a filter needs quoting, the `--cursor=<next_cursor>` to put in place of the current one). A monitor command's `not_found` (404) error hints `keenable monitors list` and `keenable monitors restore <ID>` rather than the REST route. `update` sends only the flags given. Omitted search settings keep their values. Use `--webhook` with `--event`, `--webhook-header` or `--webhook-header-env`.

`create` prints `webhook.secret` (`whsec_...`) once when you pass `--webhook`: store it to check signatures. `delete` asks first, naming the monitor. Without a terminal it refuses with exit code 1 and `code: confirmation_required` unless `--yes` is on the command line; `KEENABLE_YES` does not apply to it. Agents should confirm with the user before passing `--yes`.

v1 monitors have no CLI command since 0.13.1. Existing ones stay reachable with direct HTTP calls to `https://api.keenable.ai/v1/monitors` (with your `X-API-Key`) until that API is retired; responses carry `Deprecation` and `Sunset` headers with the date.

### Feedback

Tell Keenable whether a search, fetch, agent session, monitor or delivery helped, and which results were good or bad. Name one target and one verdict:

```sh
keenable feedback --search srh_pawn-sip-vector-sad-agua-bower-low-kou --negative \
  --result srh_pawn-sip-vector-sad-agua-bower-low-kou.1:- \
  --result srh_pawn-sip-vector-sad-agua-bower-low-kou.3:+ \
  --comment "Asked for the last 7 days; #1 is from 2025."
keenable feedback --session run-42 --positive            # once, at the end of the task
keenable feedback --delivery dlv_42 --negative --result hit_9f2c0a1b:-
keenable feedback --monitor mon_123 --positive --jq .id  # only the id
```

- `--search` / `--fetch` take the call's `id`: a top-level key in the YAML and JSON of `keenable search` and `keenable fetch` (`keenable search "query" --jq .id`; a single-URL fetch prints it on the page), and an `id: …` line on stderr with `-p`. It starts with `srh_` (search), `fch_` (fetch) or `tmc_` (Time Machine), followed by eight words, such as `srh_pawn-sip-vector-sad-agua-bower-low-kou`. It is not the `X-Request-Id` header or an error's `request_id`, which are a different value. A server that sends no `id` gets none printed.
- `--session` takes the `--session-id` the calls sent, `--monitor` a `mon_` id and `--delivery` a `dlv_` id.
- `--positive` / `--negative` is the verdict on the target as a whole.
- `--result ID:+` or `ID:-` (repeatable; search, fetch and delivery only) labels one result by its `id`. Every search result has one, `<search id>.<rank>` (1 = first), and so does every page of a multi-URL fetch, `<fetch id>.<n>` in the order of the URLs sent: `--jq '.results[].id'`, or the dimmed `id: …` line under each result (`[i/n] id: …` on each page) with `-p`. A single-URL fetch prints only the call's `id`. A delivery result's id is its `id` in `keenable monitors deliveries`. A result rating judges the result as shown: was the page relevant at that rank, and were its title and snippet right (say which in `--comment`). A result left out is not judged.
- `--comment` says what went right or wrong, in up to 2,000 characters. Never put keys, tokens or personal data in it: a comment that looks like a secret is refused (`feedback_contains_secret`, exit 8).

It prints the feedback id (`id: fbk_…` in YAML; `-p` prints `Feedback sent: fbk_…`). The same feedback sent again within 24 hours gets the same id. It works with or without an API key. Zero-data-retention organizations and calls can't send feedback (`feedback_zdr_unsupported`, exit 3). A monitor or delivery that isn't yours is `feedback_target_not_found`. The API checks the ids, result ids and comment; the CLI checks only the shape of each flag (a bad `--result` is exit 2). See [Feedback](https://docs.keenable.ai/api-reference/feedback).

When a fetched page fails because of the page or Keenable's fetching (`page_not_found`, any `target_…` code, `content_not_extracted`, `not_stored`), or a search finds nothing, `-p` ends that error (or "No results found.") with the matching command on stderr, on one line, for example `If this page should have worked, tell Keenable: keenable feedback --fetch <id> --negative --result <id>.2:- --comment "<what you expected>"` (no `--result` for a single URL). Replace `<what you expected>` before running it. After a call made with `KEENABLE_API_KEY`, `KEENABLE_API_URL` or `KEENABLE_HOME`, the line reads "tell Keenable with this call's KEENABLE_* settings": run the command with those same settings, or the feedback goes to another account or API. It is printed only when the response carried an `id`, and never in YAML or JSON output.

### Errors and exit codes in scripts

On a failed `search`, `fetch`, `monitors` or `feedback` call, YAML mode prints the structured
error on stdout (`error`, `type`, `code`, `message`, `fix`, `retry_after`, `hint`, ...)
and a one-line summary on stderr; `--json` prints the same error object as one
line of JSON. With `-p`, errors go only to stderr, and the results of a
successful call go to stdout (the header, warnings and hints stay on stderr).

A wait of a minute or more also reads as minutes and hours
(`Retry after 10m 22s (622s)`), in the hint and in the stderr summary of a
`429` (`error: Rate limit exceeded: … Retry after 10m 22s (622s)`). Out of
credits (exit 5) and a keyless rate limit add `billing_url`
(https://keenable.ai/console, or the link the API sent) after `hint`; `-p`
shows it as `Add credits: …` when credits are out. An error the API
answered ends with `status`, the HTTP status code; for the one failed page of a
single-URL fetch it is that page's status. A network error has none. A
`Failed to parse response` keeps the status when the body was not JSON (such as
`200` for an HTML page), and has none when a fetch answer was JSON without
usable `results`. When a non-2xx
answer names no error (a proxy's or gateway's page), `error` names the status:
`Request failed (HTTP 502 Bad Gateway)`. The exit code
says what failed, so a script does not need to parse the output:

| Code | Meaning |
|---|---|
| 0 | Success |
| 1 | Any other error: a local setup problem such as a bad `SSL_CERT_FILE` or an invalid `KEENABLE_API_URL` |
| 2 | Invalid arguments (the CLI's own usage error), such as an invalid `--mode`, an empty search query or a fetch argument that is not a URL |
| 3 | Authentication or permission: the key is invalid, revoked or not allowed this |
| 4 | Rate limited: wait `retry_after` seconds (or until `rate_limit_reset`), then retry |
| 5 | Out of credits: add credits at https://keenable.ai/console |
| 6 | The page or site failed (fetch): not found, blocked, timed out, unreachable |
| 7 | Network: no response from the API (proxy, DNS, TLS) |
| 8 | Invalid request: fix the arguments; retrying unchanged fails the same way |
| 9 | Server error on Keenable's side: retry later |

```bash
keenable search "query" > out.yaml
case $? in
  0) ;;                       # results in out.yaml
  4) sleep 2 ;;               # rate limited: retry later
  5) echo "out of credits" ;; # stop the run
  9) sleep 30 ;;              # Keenable server error: retry later
esac
```

With an API key, each response's `usage.balance` is what the organization has
left after the call, in US dollars (an estimate that can lag a few seconds).
YAML output includes the `usage` object as sent, and `-p` prints the balance
exactly as sent, as `Balance left: $399.996 (https://keenable.ai/console)`.
A fetch of several URLs reports one `usage` for the whole call. Older servers
send `usage.credits_remaining` instead, which `-p` shows as `Credits left: N`.

### API endpoint

Set `KEENABLE_API_URL` to send API calls somewhere other than `https://api.keenable.ai`, e.g. a local gateway that adds credentials. It must be `https://`, except `http://` to `localhost`, `127.0.0.1` or `::1`, and must not contain a user or password. `configure-mcp` still writes the production MCP URL.

```bash
KEENABLE_API_URL=http://127.0.0.1:8080 keenable search "query"
```

A stored API key is only sent to the API it was saved for. `keenable login` saves the key for the current `KEENABLE_API_URL` (production when unset), next to any key you saved for another API, so logging in under an override keeps your production key. A command run against an API with no key of its own stops with exit code 1 instead of sending the production key there. Under an override, pass a key with `KEENABLE_API_KEY`, or run `keenable login` with the override set. This keeps a `KEENABLE_API_URL` set by a project's environment from redirecting your key to another host.

Redirects are followed only within the same scheme, host and port, so the API key never follows a redirect to another host or to plain http.

### Authentication

```bash
keenable login                          # Device-code login (opens browser)
printenv KEENABLE_API_KEY | keenable login --api-key -
                                        # Save a key from stdin (CI, servers)
keenable login --non-interactive        # Agents, step 1: print the link and code as JSON, exit
keenable login --complete               # Agents, step 2: run next_step; waits for approval, saves the key
keenable logout                         # Remove the key for the current API address
keenable status                         # Account, key and balance at a glance
keenable status --json                  # The same as compact JSON (scripts, agents)
```

Agents that can't keep one command running while a person approves can log in in two steps. `keenable login --non-interactive` requests a device code, prints one line of JSON on stdout and exits without opening a browser:

```json
{"browser_url":"https://app.keenable.ai/link?code=ABCD-EFGH","verification_code":"ABCD-EFGH","expires_in":600,"interval":5,"next_step":["keenable","login","--complete","--attempt","<ID>","--interval","5","--expires-at","<UNIX_TIME>"]}
```

Show the person `browser_url` and `verification_code`, then run `next_step` as argv (not through a shell). The device code redeems the key once approved, so it is not printed and is not an argument of `next_step`: other users of the machine can read arguments. Step 1 saves it in `~/.keenable/pending-login.json` (mode 0600), and `keenable login --complete` reads it there and removes the file when the code is spent or can no longer be used. `--attempt` names the login that `next_step` belongs to: when a newer `keenable login --non-interactive` replaced it, the older `next_step` fails (exit 1) and does not collect the newer login's key. `keenable login --complete -` reads a code from stdin; a code passed as an argument still works, with a warning. `keenable login --complete` polls every `--interval` seconds until `--expires-at` (without them: every 5 seconds, at most 10 minutes), saves the key like `keenable login` and prints `{"ok":true}`, plus the `org_id`, `key_id` and `label` of the new key when the API sends them (never the key itself). The device code is short-lived (`expires_in` seconds) and single-use. On failure, both steps print a JSON error with `error`, `message` and `hint` (plus `type`, `code`, `fix` and `docs_url` when the API sent them) on stdout and an `error: …` line on stderr, and exit 1 for an expired, denied or invalid code or a local error, 7 for a network error. `--complete` exits 9 when Keenable's login service keeps failing: the code is still valid, so run the same `--complete` again later. When the API refuses the code request, `--non-interactive` exits with the same codes as search and fetch: 3 authentication, 4 rate limited, 5 out of credits, 6 not found (for example a `KEENABLE_API_URL` with a wrong path), 8 invalid request, 9 server error. Plain `keenable login` still waits for the approval in one command; when stdin isn't a terminal, it points at the two-step flow on stderr. Set `KEENABLE_NON_INTERACTIVE=1` in an agent's environment to make a plain `keenable login` run as `keenable login --non-interactive`; `--api-key` and `--complete` work as before.

Give the key on stdin (`--api-key -`). `keenable login --api-key <KEY>`, with the key as an argument, is refused with exit code 2 and saves nothing: a key passed as an argument is visible to other processes on the machine and lands in shell history. CLI 0.14.1 and earlier accept it. The key is stored in `~/.keenable/config.json` (mode 0600, in a 0700 directory). `configure-mcp` also writes it into each configured client's MCP config; `logout` lists those clients, and `keenable reset --all` removes it from them.

#### Checking the login: `keenable status`

`keenable status` shows the key the CLI would use and where it comes from (`KEENABLE_API_KEY` or the saved key), the user and organization it belongs to, the organization's balance, the API address and the search mode set with `keenable config` (`default_search_mode`, or `forced_search_mode`, which wins over `--mode`). It calls `GET /v1/auth/user` and `GET /v1/billing`, both free. Keys are shown masked (`keen_…wxyz`): the `keen_` prefix and the last 4 characters.

```console
$ keenable status

👀  keenable status

   ✓  Logged in to Example Inc as dev@example.com
    Key: keen_…wxyz (from ~/.keenable/config.json)
    Balance: $12.34 (https://keenable.ai/console)
    API: https://api.keenable.ai
    Default mode: not set (the server's default applies)
```

The report goes to stdout (so `keenable status > file` keeps it); the header, warnings and hints go to stderr. `--json` prints one line of JSON on stdout instead:

```json
{"authenticated":true,"key_source":"config","key":"keen_…wxyz","api_url":"https://api.keenable.ai","user":{"email":"dev@example.com","display_name":"Ada Lovelace"},"org":{"id":"org_…","name":"Example Inc"},"balance":{"available":"12.34","currency":"usd"},"billing_url":"https://keenable.ai/console","default_search_mode":null,"forced_search_mode":null,"cli_version":"…"}
```

`key_source` is `flag`, `env`, `config`, or `null` without a key. `balance.available` is the API's exact `amount_decimal` string. Without a key, `status` calls no Keenable API and exits 0 with `{"authenticated":false,"key_source":null,"api_url":…,"tier":"keyless",…,"hint":…}` (the text output still runs the hourly update check against GitHub, as every human-facing command does). When keys are saved only for other API addresses (see [API endpoint](#api-endpoint)), it reports `authenticated: false` with `key_saved_for` listing those addresses, and never sends their keys. A rejected key exits 3 with the usual error output (on stdout with `--json`), a network failure exits 7; server text that echoes the key is masked first. An answer from `GET /v1/auth/user` without an organization (not the Keenable API) exits 1. If only the balance can't be read, `balance` is `null`, a warning goes to stderr, and the exit code is 0.

### Checking the setup: `keenable doctor`

`keenable doctor` runs local and remote health checks and reports each as ok (✓), warn (⚠) or fail (✗), with the fix:

| Check | What it looks at |
|---|---|
| `cli_version` | This version; a warning when a newer release is out, or when GitHub can't be asked |
| `api_url` | `KEENABLE_API_URL`, when set, is a valid API address |
| `certificates` | `SSL_CERT_FILE` / `SSL_CERT_DIR` are usable; which CAs are trusted |
| `proxy` | The proxy requests go through (passwords are never shown) |
| `api_reachable` | The API answers: a keyless `GET /v1/billing` (free) |
| `api_key` | Where the key comes from and whether the API accepts it (`GET /v1/auth/user`, free); no key is a warning (free tier) |
| `daemon` | Whether the background daemon runs, and is this binary's version and build |
| `mcp_clients` | Each detected AI client: configured or not, and the issues `configure-mcp` would list (a config file it can't parse is named in the fix, since `configure-mcp` won't rewrite it) |

```console
$ keenable doctor

👀  keenable doctor

   ✓  CLI version: keenable …, the latest version
   ✓  API address: https://api.keenable.ai
   ✓  Certificates: Trusting bundled Mozilla roots; OS certificate store (121 certificates)
   ✓  Proxy: None (direct connection)
   ✓  API reachable: https://api.keenable.ai answered in 87 ms
   ✓  API key: Logged in to Example Inc as dev@example.com (key keen_…wxyz from ~/.keenable/config.json)
   ✓  Daemon: Not running; the next search or fetch starts it
   ⚠  MCP clients: Not configured: Cursor
      - Cursor: not configured (keenable configure-mcp --cursor)
      - Fix: Run keenable configure-mcp --cursor

   ⚠  No failures, 1 warning
```

The text goes to stderr. `--json` prints one line on stdout instead: `{"ok": bool, "checks": [{"name", "status", "message", "fix"?}, ...]}`, where `status` is `ok`, `warn` or `fail`, `fix` appears only on a warning or failure, and `mcp_clients` also has `clients: [{"name", "flag", "configured", "issues"}]`. The exit code is 1 when any check failed, else 0 (warnings don't count). `doctor` changes nothing: it writes no config (not even the update-check cache), and neither starts nor stops the daemon. It takes `KEENABLE_API_KEY` like `status`, and never sends the saved key to another API address. An invalid `KEENABLE_API_URL` is a failed `api_url` check, and the checks that need the API are skipped.

### Use with coding agents: agent skills

The [`skills/`](skills/) folder holds [Agent Skills](https://agentskills.io) that teach coding agents to search and read the web with `keenable search` and `keenable fetch`:

| Skill | What it does |
|---|---|
| `keenable` | Router for any live-web task: picks the skill below, and holds install, login, cost and error rules |
| `keenable-search` | Web search (`keenable search`): current facts, news, versions, prices, error messages, sources, narrowed by site and date |
| `keenable-fetch` | Page reading (`keenable fetch`): a URL the user gives or a search result, as markdown, with `--prompt`, live reads and several URLs per call |
| `keenable-research` | Multi-source research with a cited report: splits the question, searches in parallel, reads and cross-checks sources |
| `keenable-docs-lookup` | Reads current official docs, changelogs and release notes before writing code against a library or API |
| `keenable-monitors` | Creates standing searches, reads each delivery and manages schedules |

Install them with the CLI. The skills are built into the binary, so the installed skills always match the installed CLI:

```bash
keenable setup                                # Which agents have the skills, and whether they are up to date
keenable setup skills                         # Every detected agent, user level (asks first)
keenable setup skills --agent claude-code,codex   # Only these agents
keenable setup skills --project               # Into this project (.claude/skills, .agents/skills, ...)
keenable setup skills --dry-run               # Show what would change
keenable setup skills --remove                # Remove what it installed
keenable setup mcp --all                      # Same as keenable configure-mcp --all
```

Supported agents and where the skills go (`--agent`, user level, `--project`): Claude Code (`claude-code`, `~/.claude/skills`, `.claude/skills`), Codex (`codex`, `~/.agents/skills`, `.agents/skills`), Cursor (`cursor`, `~/.cursor/skills`, `.agents/skills`), Gemini CLI (`gemini`, `~/.gemini/skills`, `.agents/skills`), OpenCode (`opencode`, `~/.config/opencode/skills`, `.agents/skills`), Windsurf (`windsurf`, `~/.codeium/windsurf/skills`, `.windsurf/skills`), Devin (`devin`, `~/.config/devin/skills`, `.devin/skills`) and GitHub Copilot (`copilot`, `~/.copilot/skills`, `.agents/skills`). An absolute `CLAUDE_CONFIG_DIR` moves Claude Code's user folder, and an absolute `XDG_CONFIG_HOME` moves OpenCode's and Devin's, as in those agents, unless `KEENABLE_HOME` is set; `--project` folders stay in the project. Without `--agent` it installs for every agent whose folder exists.

`setup skills` lists every folder before it writes, and asks first. `--yes` or `KEENABLE_YES=1` skips the question; without a terminal and without either, it exits 1. The skills pre-approve only the read-only `keenable search` and `keenable fetch` in Claude Code (`allowed-tools`; the router also `status` and `doctor`), so run inside Claude Code (`CLAUDECODE=1`) only `--yes` on the command line installs them there. A skill folder that `setup skills` did not install (for example from `npx skills add`) is left alone unless you pass `--force`. It never writes or deletes through a link at or inside a skill folder: such a link, or a folder that now resolves elsewhere than where it was installed, is left alone (with `--force`, in a folder it takes over, a link at a skill file path is replaced by the file, never changing its target; a link in a folder it installed must be removed first). A linked skills folder, such as `~/.claude/skills`, is followed, and the plan shows where it leads. Each skill file it owns (writes, or takes over with `--force`) is recorded in `~/.keenable/config.json`, each file it changes is logged in `~/.keenable/changes.jsonl`, and `--remove` deletes exactly those files, edited or not. After `keenable update`, run the same install command again (same `--agent` and `--project`, from the same project folder) to update the skills.

Without the CLI's installer, `npx skills add keenableai/keenable-cli` installs the same skills from this repository.

### MCP setup

```bash
keenable configure-mcp                  # Show client status
keenable configure-mcp --all            # Configure all detected clients
keenable configure-mcp --cursor         # Configure a specific client
keenable configure-mcp --all --yes --verify   # Configure, then check that a search works
keenable configure-mcp --claude-code --keep-builtin-tools   # Add Keenable, keep WebSearch/WebFetch on
keenable reset --all                    # Remove Keenable from all clients
```

`configure-mcp` and `reset` ask before they change a client's config. `--yes` skips the question; so does `KEENABLE_YES=1` in the environment. It does not cover `keenable monitors delete`, which only an explicit `--yes` skips. `KEENABLE_YES` applies in a terminal too, so set it only where nobody should be asked. Without a terminal on stdin and without either, `configure-mcp` and `reset` stop with exit code 1 instead of changing your clients' configs; the one exception is `configure-mcp` after you chose "Proceed and don't ask again" at its prompt, which it remembers (`reset` always asks).

Before it changes anything, `configure-mcp` lists each client with the files it writes, and each project `.claude/settings.local.json` (under `~/dev`, `~/projects`, `~/src`, `~/repos`, `~/work`, `~/code` and `~`) whose allow list loses `WebSearch` / `WebFetch`. It prints that list under `--yes` too. Every file it or `reset` changes gets a line in `~/.keenable/changes.jsonl`: the time, command, client, file, and each key added or removed with its previous value (MCP entries by name only, since they can hold your key). `reset` puts back the allow entries `configure-mcp` removed. A file that is gone is skipped with a warning; one that can't be read or parsed makes `reset` exit 1, and the next `reset` retries it. A file `configure-mcp` fails to write (such as `~/.claude/settings.json`) makes it exit 1.

By default, for Claude Code and OpenCode, `configure-mcp` also turns off the built-in search tools (`WebSearch` / `WebFetch`, OpenCode's `websearch`). `--keep-builtin-tools` adds Keenable and leaves them, and every allow list, alone; status mode then shows "Built-in search tools kept on" instead of an issue.

Run inside Claude Code (`CLAUDECODE=1`), a `configure-mcp` or `reset` run that would change Claude Code's own tool permissions needs `--yes` on the command line, or an answer at the prompt. `reset` lists those permission changes before it asks. `KEENABLE_YES` and "don't ask again" don't count for that run, so an agent can't approve changes to its own tools: it has to ask you first.

Supported clients: Claude Code, Cursor, Devin Desktop (`--devin`, writes `~/.config/devin/mcp_config.json`), Windsurf (`--windsurf`, writes the legacy `~/.codeium/windsurf/mcp_config.json`), Codex, OpenCode.

`--verify` runs one search (`"keenable"`, 1 result) against `https://api.keenable.ai`, the API client configs point at, with the key they get (keyless without one), and prints `Verify: search ok (87 ms)`. A failed search prints the error and its fix, and `configure-mcp` exits 1. `keenable configure-mcp --verify` without client flags checks without configuring anything, with the keys the configured clients hold: one search per distinct key, labeled with the clients that send it (`Verify (Cursor): search ok (87 ms)`; keys are never shown), so a revoked key in any client fails the check with the `keenable login` fix. A client whose entry points at another server, or whose config can't be read, fails the check without its key being sent anywhere. With no client configured, it uses the stored key, the one `configure-mcp` would give them.

### Settings

```bash
keenable config                                   # Show all settings
keenable config set default_search_mode realtime  # Mode when --mode isn't given
keenable config set forced_search_mode pro        # Mode for every search, even with --mode (a different --mode warns on stderr)
keenable config get default_search_mode
keenable config unset default_search_mode
keenable config unset skip_setup_confirmation    # Ask again before configure-mcp changes client configs
```

`skip_setup_confirmation` (`true` / `false`) is what "Proceed and don't ask again" at the `configure-mcp` prompt saves.

Settings live in `~/.keenable/config.json`. An unknown key or a value that isn't allowed is a usage error, exit code 2 (0.6.1 and older exit 1).

### Behind a proxy

The CLI honors `HTTPS_PROXY` / `HTTP_PROXY` / `NO_PROXY`. It trusts its bundled Mozilla roots plus the OS certificate store; when `SSL_CERT_FILE` or `SSL_CERT_DIR` is set, those replace the OS store. A TLS-intercepting proxy works once its CA is in that bundle:

```bash
export HTTPS_PROXY=http://proxy.internal:3128
export SSL_CERT_FILE=/etc/ssl/certs/ca-bundle-with-proxy-ca.pem
keenable search "query"
```

The background daemon (macOS/Linux) exits after 5 minutes idle. It restarts on its own when the proxy or certificate variables change, so there is nothing to do after changing them. Commands run with `KEENABLE_API_KEY` or `-v` skip the daemon.

No command takes a key as an argument: `--api-key <KEY>` is refused with exit code 2 before any request, because arguments are visible to other processes on the machine and land in shell history. For a one-off key set `KEENABLE_API_KEY`; to save one, pipe it to `keenable login --api-key -`. CLI 0.15.0 refuses it on `login` only, 0.14.1 and earlier accept it everywhere.

An empty `--api-key` value (for example `--api-key "$UNSET_VAR"`) is an error with exit code 1 on `search`, `fetch` and `login`, so a missing key never silently turns into an anonymous request or replaces your saved key. An empty `KEENABLE_API_KEY` is ignored with a warning on stderr.

### Docs from the terminal

```bash
keenable docs                                     # Open the CLI reference in your browser
keenable docs fetch                               # Open the fetch section
keenable docs errors invalid_api_key              # Open one error code's section
keenable docs errors invalid_api_key --print      # Print the URL instead (scripts, agents)
```

`keenable docs` opens the page when stdout is a terminal. With `--print`, or when stdout is piped, it prints only the URL on stdout. Topics: `cli` (the default), `install`, `login`, `mcp`, `search`, `fetch`, `monitors`, `feedback`, `config`, `status`, `session`, `errors`, `exit-codes`, `update`, `proxy`, `api-url`, `api`, `rate-limits`; an unknown topic exits 2 and lists them. An error code this CLI doesn't know still gets a link, with a warning on stderr.

## Updating

The CLI checks for updates automatically (once per hour). To update manually:

```bash
keenable update                                        # Installer-script installs
brew update && brew upgrade keenable-cli               # Homebrew
npm install -g @keenable/cli@latest                    # npm
```

To see whether a newer version exists without installing anything:

```bash
keenable update --check                                # Current and latest version, and how to update
keenable update --check --json                         # The same as one-line JSON (for scripts)
```

`--check` also says how this binary was installed (`installer`, `homebrew`,
`npm` or `other`) and which command updates it. It exits 0 whether or not an update
exists, and 7 when the latest version can't be fetched from GitHub (with a
hint about `HTTPS_PROXY` / `NO_PROXY` when the connection failed). The JSON
output looks like:

```json
{"current":"0.6.1","latest":"0.7.0","update_available":true,"install_method":"installer","update_command":"keenable update"}
```

What changed in each version: [CHANGELOG.md](CHANGELOG.md).

## Help and feedback

- Docs: [docs.keenable.ai/cli](https://docs.keenable.ai/cli) (`keenable docs [topic]` opens the right page), and `keenable <command> --help`
- Bugs and feature requests: [GitHub issues](https://github.com/keenableai/keenable-cli/issues/new/choose)
- Account, billing or API questions: support@keenable.ai
- Security: see [SECURITY.md](SECURITY.md)
- News and releases: [@KeenableAI on X](https://x.com/KeenableAI)

## Contributing

Issues and pull requests from anyone are welcome, from a typo fix to a new flag.

1. Look for an open issue, or [open one](https://github.com/keenableai/keenable-cli/issues/new/choose) to talk through a bigger change first.
2. Fork the repo, make the change on a branch, and run `cargo test`.
3. Open a pull request. A maintainer reviews it and runs the live-API tests.

Issues labelled [good first issue](https://github.com/keenableai/keenable-cli/issues?q=is%3Aopen+label%3A%22good+first+issue%22) or [help wanted](https://github.com/keenableai/keenable-cli/issues?q=is%3Aopen+label%3A%22help+wanted%22) are ready to pick up. Setup and conventions: [CONTRIBUTING.md](CONTRIBUTING.md).

## License

[MIT](LICENSE)
