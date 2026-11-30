# Keenable CLI

[![Latest release](https://img.shields.io/github/v/release/keenableai/keenable-cli)](https://github.com/keenableai/keenable-cli/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

Web search, page fetch and monitors for AI agents, from your terminal or over MCP.

[Keenable](https://keenable.ai) is a web search engine built for AI agents: fresh results with URLs to cite, and any page as clean markdown. The CLI lets you and your agents:

- **search** the web and **fetch** pages, with no account needed to start,
- add Keenable search to Claude Code, Cursor, Codex and other clients with one command (`configure-mcp`),
- run **monitors** that watch the web for news about a topic.

Output is YAML by default, so agents and scripts can read it, and readable with `-p`. *(next release)* `--json` prints the same data as compact one-line JSON, and `-p` prints its results on stdout (so `-p > file` keeps them), with the header, warnings, hints and errors on stderr. Full reference: **[docs.keenable.ai/cli](https://docs.keenable.ai/cli)**.

**Contributions welcome.** Found a bug or missing a flag? [Open an issue](https://github.com/keenableai/keenable-cli/issues/new/choose). Want to fix it yourself? Pull requests are welcome; [good first issues](https://github.com/keenableai/keenable-cli/issues?q=is%3Aopen+label%3A%22good+first+issue%22) are a place to start, and [CONTRIBUTING.md](CONTRIBUTING.md) has the setup. Follow [@KeenableAI on X](https://x.com/KeenableAI) for releases and news.

## Installation

**Homebrew (macOS + Linux):**

```bash
brew install keenableai/tap/keenable-cli
```

**Shell (macOS + Linux):**

```bash
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/keenableai/keenable-cli/releases/latest/download/keenable-cli-installer.sh | sh
```

**PowerShell (Windows):**

```powershell
irm https://github.com/keenableai/keenable-cli/releases/latest/download/keenable-cli-installer.ps1 | iex
```

The PowerShell installer covers Windows on x86_64 and, *(next release)*, on Arm (`aarch64-pc-windows-msvc`).

**npx, no install (Node.js)** *(next release)*: every release carries an npm package that downloads that release's binary for your platform on first run:

```bash
npx --yes --package https://github.com/keenableai/keenable-cli/releases/latest/download/keenable-cli-npm-package.tar.gz keenable search "rust async runtime"
```

**GitHub Actions:**

```yaml
- uses: keenableai/keenable-cli@main    # or a release tag (vX.Y.Z) from the next release on
  with:
    version: latest                     # or a release such as 0.12.0
    api-key: ${{ secrets.KEENABLE_API_KEY }}   # optional: runs keenable login --api-key - with it
- run: keenable search "rust async runtime" --json
```

The action runs the release's own installer script (Linux, macOS, Windows), adds the binary to `PATH`, and passes the key to `keenable login --api-key -` on stdin. Its outputs are `version` (`keenable --version`) and `path` (the folder that holds the binary). It installs outside `$CARGO_HOME`, so pin `version` rather than running `keenable update`.

**Docker** (built from this repository; no image is published):

```bash
docker build -t keenable https://github.com/keenableai/keenable-cli.git
docker run --rm keenable search "rust async runtime"
docker run --rm -e KEENABLE_API_KEY keenable fetch https://example.com
```

**From source:**

```bash
cargo install --git https://github.com/keenableai/keenable-cli
```

### Verify a download

*(next release)* Release archives carry GitHub build provenance: check that one was built by this repository's release workflow with the [GitHub CLI](https://cli.github.com/):

```bash
gh attestation verify keenable-cli-x86_64-unknown-linux-gnu.tar.gz --repo keenableai/keenable-cli
```

Each archive also has a `.sha256` file next to it on the releases page.

### Shell completions

*(next release)* `keenable completion <shell>` prints a completion script for bash, zsh, fish, PowerShell or elvish, so Tab completes subcommands and flags. Load it from your shell's startup file, or save it once:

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

*(next release)* Every archive on the [releases page](https://github.com/keenableai/keenable-cli/releases/latest) includes man pages in `man/man1`: `keenable.1` and one page per subcommand (`keenable-search.1`, `keenable-monitors-create.1`, ...), generated from the same definitions as `--help`. After unpacking an archive:

```bash
man -M "$PWD/man" keenable                    # read them from the unpacked archive
export MANPATH="$PWD/man:$(manpath)"          # or add the folder to MANPATH, then: man keenable-search
sudo cp man/man1/*.1 /usr/local/share/man/man1/   # or install them system-wide
```

Homebrew keeps the archive's man pages in `$(brew --prefix)/share/keenable-cli/man` (read them with `man -M "$(brew --prefix)/share/keenable-cli/man" keenable`). The installer scripts install only the binary.

## Quick start

```bash
# Search the web (works without login)
keenable search "rust async patterns" -p

# Login for higher rate limits
keenable login

# Check which account, key and balance the CLI uses (next release)
keenable status

# Check the whole setup: network, key, daemon, MCP clients (next release)
keenable doctor

# Configure MCP for your AI clients (Claude Code, Cursor, etc.)
keenable configure-mcp --all

# Or teach your coding agents to use the CLI: install the agent skills (next release)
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

> This README follows `main`. Flags marked *(next release)* are merged but not released yet; `keenable <command> --help` always shows what your installed version takes.

## Usage

### Search

```bash
keenable search "query"                                    # YAML output (for agents)
keenable search "query" -p                                 # Pretty output (for humans)
keenable search "query" --json                             # Compact one-line JSON (for scripts, e.g. | jq; next release)
keenable search "query" --fields title,url                 # Only these keys of each result, as JSON (next release)
keenable search "query" --jq '.results[].url'              # Built-in jq filter: one URL per line (next release)
echo "rust async" | keenable search -                      # Read the query from stdin (next release)
keenable search --batch "rust async" "tokio select"        # One search per query, one JSON line each (next release)
cat queries.txt | keenable search --batch -                # One query per line from stdin, up to 100 (next release)
keenable search "query" --mode realtime                    # Fastest response (pro or realtime; default: pro, deeper retrieval)
keenable search "query" --max-results 25                   # More results (1-50, default 10)
keenable search "AI news" --site techcrunch.com            # Restrict to site
keenable search "query" --exclude-domain spam.com          # Never these domains
keenable search "query" --published-after 2026-01-01       # Date filter
keenable search "query" --acquired-before 2026-05-01       # Date filter
keenable search "query" --snippet-max-length 2000          # Longer snippets (180-10000)
keenable search "query" --query-time 2026-01-01T00:00:00Z  # Point-in-time search
keenable search "query" --session-id agent-run-42          # Group related calls in a session
keenable search "query" --objective "Find the tokio docs page on spawn_blocking"   # Say what the search is for (used in ranking)
keenable search "query" --moderation strict                # Remove unsafe results, moderate or strict (next release)
KEENABLE_API_KEY="$KEY" keenable search "query"            # Use a specific API key (or --api-key)
```

Works without login (free tier). Log in for higher rate limits.

*(next release)* A query of `-` reads the query from stdin: all of it, trimmed,
with its lines joined by single spaces (to search for `-` itself, pipe it in:
`echo - | keenable search -`).
Empty stdin is a usage error (exit 2), and so is `-` when stdin is a terminal,
so the command never waits for typing. *(next release)* When stdin holds several
lines, a `warning: N lines on stdin were joined into one query; use --batch to run
one search per line` goes to stderr; the search itself is unchanged.

*(next release)* `--batch` runs one search per query: each argument, or each line
of stdin for `-` (trimmed; blank lines and lines starting with `#` skipped), up to
100 queries, at most 4 in flight, each retried as `--retries` allows. Output is
JSON Lines on stdout, one compact object per query in input order:
`{"query": ..., plus the search response}`, or `{"query": ..., "error": {...}}`
with the error object a single search prints. `--fields` and `--jq` apply to each
successful line; error lines print whole. `-p` prints each query's results under
its own `[i/n] "query"` label. The run exits 0 when at least one query succeeded
(each failure also prints `error: "<query>": …` on stderr), and otherwise exits
with the code of the most common error. `--jsonl` without `--batch` prints the one
query's result as such a line. Without `--batch`, several queries are a usage error
(exit 2), as before.

*(next release)* `--moderation moderate` or `--moderation strict` removes results a safety model
judges unsafe at that level; results are removed, never replaced, so a search
can return fewer results or none. An empty value (`--moderation ""`) is the same
as leaving the flag out. It works in the `pro` and `realtime` modes; the API
rejects it (exit 8) for a URL query fetched as-is. When the API reports a deprecated request parameter, YAML (and JSON) output
carries its `warnings` list and each warning also goes to stderr as a
`warning: …` line; `-p` prints each warning on stderr.

#### Picking fields and filtering with jq

*(next release)* `--fields` and `--jq` work on `search`, `fetch` and `monitors`, and both print JSON:

```bash
keenable search "rust async" --fields title,url                      # {"query":…,"results":[{"title":…,"url":…},…],…}
keenable search "rust async" --jq '.results[].url'                   # One URL per line
keenable search "rust async" --fields title,url --jq '.results[] | "\(.title): \(.url)"'
```

`--fields a,b` (comma-separated, repeatable) keeps only those keys in each
result: each search result, the fetched page (each entry of `results` with
several URLs), each monitor, result, run or delivery of a `monitors` list, or
the one object `monitors get`, `create` and the like print. Other top-level keys
(`query`, `usage`, `next_cursor`, ...) stay. A field that no result has prints
`warning: field "x" is not in any result` on stderr. A failed `{url, error}`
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
- Anything else is rejected with an `invalid_filter` error naming the field,
  the entry and the reason, and the command exits 8: paths (`un.org/press`),
  a dot or wildcard on a host that isn't a public suffix (`.un.org`,
  `*.un.org`), a bare suffix (`com`, `co.uk`), IP addresses, `user@host` and
  invalid hosts. Private-suffix hosts such as `github.io` or `blogspot.com`
  are accepted.
- Spaces around comma-separated entries are trimmed. A blank entry, such as
  `--exclude-domain ""` or the trailing piece of `a.com,`, is sent as `""` and
  the server rejects it with `invalid_filter`. When a script builds the flag
  from a variable that may be empty, omit the flag instead.
- If every result is excluded, the response can be empty. Response warnings
  are printed in YAML and shown above the results with `-p`.

### Fetch

```bash
keenable fetch https://example.com      # Fetch page content
keenable fetch https://example.com -p   # Pretty output
keenable fetch https://example.com --json   # Compact one-line JSON (next release)
keenable fetch https://example.com --jq .content   # Just the page text, as plain text (next release)
keenable fetch https://a.com https://b.com   # Several pages in one call (1 to 20 URLs, each once)
keenable fetch https://a.com https://b.com --jsonl   # One JSON line per page or {url, error} (next release)
printf "https://a.com\nhttps://b.com\n" | keenable fetch -   # URLs from stdin, one per line (next release)
cat urls.txt | keenable fetch - -p                         # Same, pretty output (next release)
keenable fetch https://example.com --max-age-hours 0    # Read the live page
keenable fetch https://example.com --max-age-hours 24   # Re-read the page if the stored copy is older (0 to 720, fractions allowed)
keenable fetch https://example.com --max-age-hours -1   # Stored copy only, of any age, never the live page (next release)
keenable fetch https://example.com --prompt "List all pricing tiers"   # LLM extraction instead of the full page
keenable fetch https://example.com --schema @plans.json   # Typed answer in `structured` (JSON Schema inline or @file, root type object)
keenable fetch https://example.com --links 50 --images 5  # Links (1 to 1000) and images (0 to 25) found on the page
keenable fetch https://example.com --max-chars 200000   # Raise the 50000-char content cap
keenable fetch https://example.com --session-id agent-run-42   # Group with related calls in a session
```

With a key (`keenable login`, `--api-key` or `KEENABLE_API_KEY`), fetch sends one `POST /v1/fetch` for all URLs. The call counts as one request toward the rate limit, and each page is billed at the fetch price. Without a key, fetch sends one `POST /v1/fetch/public` for up to 20 URLs (next release; before, one URL) through the free tier (the call counts once toward the keyless per-second limit, each URL once toward the hourly limit), with every option a keyed fetch takes (next release; 0.12.0 and older took only `--max-chars`, `--prompt` and `--max-age-hours` without a key, and stopped on `--schema`, `--links` or `--images` with `API key required`).

*(next release)* `--jsonl` prints one compact JSON line per URL, in order (the page, or `{url, error}`), instead of the `results` object; the call's other keys, such as `usage`, are not printed. `--fields` / `--jq` apply to each page line; a failed entry prints whole. With one URL it is the same as `--json`.

*(next release)* A `-` among the URLs is replaced, in its place, by the URLs read from stdin: one per line, trimmed, with blank lines and lines starting with `#` skipped (`keenable fetch https://a.com -` works). Each URL must be an absolute `http://` or `https://` URL (anything else, from argv or stdin, is a usage error, exit 2, before any request). `-` can appear once, and the total after reading stdin must still be 1 to 20 URLs; anything else, or `-` when stdin is a terminal, is a usage error (exit 2) before any request. Without a key, the 10-URL limit applies to the total.

*(next release)* `--live` (removed in 0.6.1) is back as a deprecated alias of `--max-age-hours 0`, so scripts written for 0.6.0 keep working: it prints `warning: --live is deprecated; use --max-age-hours 0` on stderr and is left out of `--help`. Passing both `--live` and `--max-age-hours` is a usage error (exit code 2).

One URL prints the page as before. Several URLs print `results`: one page or `{url, error}` per URL, in the order given; `-p` shows each in turn. A page can also carry `image`, `favicon`, `images`, `links`, `structured`, `answer_error` (why `structured` is missing) and `stale` (an older stored copy, because a fresh read failed). The command fails only when the call fails as a whole or every URL failed; then it exits with the code of the most common page error.

When content is cut at the character cap, it ends with the API's truncation note and the YAML output carries `truncated: true`.

### Monitors

A monitor watches the web for news about a topic: every newly crawled page that is news about it is kept as a result of that monitor, and sent to your webhook or returned in scheduled runs. Monitors need an API key (`keenable login`); they are free for now, with up to 100 active monitors per organization. See [Monitors](https://docs.keenable.ai/products/monitors).

```bash
keenable monitors create "new open-weights LLM releases" --every 1d     # Daily runs
keenable monitors create "Series A rounds in robotics" --cron "0 9 * * 1-5" --timezone Europe/Paris
keenable monitors create "CVE in OpenSSL" --webhook https://example.com/hook   # Each result to a webhook as it is found
keenable monitors list -p                                               # Your organization's monitors
keenable monitors list --json                                           # The same as compact JSON (next release)
keenable monitors list --fields id,name,status                          # Only these keys of each monitor (next release)
keenable monitors results mon_123 --min-importance 4 -p                 # The important results it found
keenable monitors update mon_123 --every 6h                             # Change only what you pass
keenable monitors trigger mon_123                                       # Run now
keenable monitors runs mon_123 --limit 1                                # The latest run
keenable monitors pause mon_123                                         # Stop it for a while (resume to restart)
keenable monitors delete mon_123 --yes                                  # Delete it and its results
```

`create` prints `webhook.secret` (`whsec_...`) once when you pass `--webhook`: store it to check signatures. By default a webhook gets the lifecycle and run events plus `monitor.result.found` and `monitor.result.changed`, and `monitor.page.changed` once a page is attached; `--event` sends only the events you list. `--idempotency-key` makes a retried create return the same monitor. Output is YAML by default, compact JSON with `--json` *(next release)* and readable with `-p`; errors and exit codes are the same as for search and fetch. `delete` asks first, naming the monitor. Without a terminal it refuses with exit code 1 and `code: confirmation_required` unless `--yes` is on the command line; `KEENABLE_YES` does not apply to it (next release), since the delete can't be undone. Agents should confirm with the user before passing `--yes`.

### Errors and exit codes in scripts

On a failed `search`, `fetch` or `monitors` call, YAML mode prints the structured
error on stdout (`error`, `type`, `code`, `message`, `fix`, `retry_after`, `hint`, ...)
and a one-line summary on stderr; `--json` prints the same error object as one
line of JSON *(next release)*. With `-p`, errors go only to stderr; from the next
release the results of a successful call go to stdout (the header, warnings and
hints stay on stderr).

*(next release)* A wait of a minute or more also reads as minutes and hours
(`Retry after 10m 22s (622s)`), in the hint and in the stderr summary of a
`429` (`error: Rate limit exceeded: … Retry after 10m 22s (622s)`). Out of
credits (exit 5) and a keyless rate limit add `billing_url`
(https://keenable.ai/console, or the link the API sent) after `hint`; `-p`
shows it as `Add credits: …` when credits are out. The exit code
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

A stored API key is only sent to the API it was saved for. `keenable login` saves the key for the current `KEENABLE_API_URL` (production when unset), next to any key you saved for another API, so logging in under an override keeps your production key. A command run against an API with no key of its own stops with exit code 1 instead of sending the production key there. Under an override, pass a key with `KEENABLE_API_KEY` or `--api-key`, or run `keenable login` with the override set. This keeps a `KEENABLE_API_URL` set by a project's environment from redirecting your key to another host.

Redirects are followed only within the same scheme, host and port, so the API key never follows a redirect to another host or to plain http.

### Authentication

```bash
keenable login                          # Device-code login (opens browser)
printenv KEENABLE_API_KEY | keenable login --api-key -
                                        # Save a key from stdin (CI, servers)
keenable login --api-key <KEY>          # Save API key directly
keenable login --non-interactive        # Agents, step 1: print the link and code as JSON, exit
keenable login --complete <DEVICE_CODE> # Agents, step 2: run next_step; waits for approval, saves the key
keenable logout                         # Remove the key for the current API address
keenable status                         # Account, key and balance at a glance (next release)
keenable status --json                  # The same as compact JSON (scripts, agents; next release)
```

Agents that can't keep one command running while a person approves can log in in two steps (next release). `keenable login --non-interactive` requests a device code, prints one line of JSON on stdout and exits without opening a browser:

```json
{"browser_url":"https://app.keenable.ai/link?code=ABCD-EFGH","verification_code":"ABCD-EFGH","expires_in":600,"interval":5,"next_step":["keenable","login","--complete","<DEVICE_CODE>","--interval","5","--expires-at","<UNIX_TIME>"]}
```

Show the person `browser_url` and `verification_code`, then run `next_step` as argv (not through a shell). The device code redeems the key once approved, so it is only in `next_step`, never on stderr. To keep it out of the process list, replace it in `next_step` with `-` and pipe it in: `printf '%s\n' "$DEVICE_CODE" | keenable login --complete - --interval 5 --expires-at <UNIX_TIME>`. `keenable login --complete <DEVICE_CODE>` polls every `--interval` seconds until `--expires-at` (without them: every 5 seconds, at most 10 minutes), saves the key like `keenable login` and prints `{"ok":true}`, plus the `org_id`, `key_id` and `label` of the new key when the API sends them (never the key itself). The device code is short-lived (`expires_in` seconds) and single-use. On failure, both steps print a JSON error with `error`, `message` and `hint` (plus `type`, `code`, `fix` and `docs_url` when the API sent them) on stdout and an `error: …` line on stderr, and exit 1 for an expired, denied or invalid code or a local error, 7 for a network error. `--complete` exits 9 when Keenable's login service keeps failing: the code is still valid, so run the same `--complete` again later. When the API refuses the code request, `--non-interactive` exits with the same codes as search and fetch: 3 authentication, 4 rate limited, 5 out of credits, 6 not found (for example a `KEENABLE_API_URL` with a wrong path), 8 invalid request, 9 server error. Plain `keenable login` still waits for the approval in one command; when stdin isn't a terminal, it points at the two-step flow on stderr. Set `KEENABLE_NON_INTERACTIVE=1` in an agent's environment to make a plain `keenable login` run as `keenable login --non-interactive` (next release); `--api-key` and `--complete` work as before.

Prefer `--api-key -`: a key passed as an argument is visible to other processes on the machine and lands in shell history. The key is stored in `~/.keenable/config.json` (mode 0600, in a 0700 directory). `configure-mcp` also writes it into each configured client's MCP config; `logout` lists those clients, and `keenable reset --all` removes it from them.

#### Checking the login: `keenable status`

*(next release)* `keenable status` shows the key the CLI would use and where it comes from (`--api-key`, `KEENABLE_API_KEY`, or the saved key), the user and organization it belongs to, the organization's balance, the API address and the search mode set with `keenable config` (`default_search_mode`, or `forced_search_mode`, which wins over `--mode`). It calls `GET /v1/auth/user` and `GET /v1/billing`, both free. Keys are shown masked (`keen_…wxyz`): the `keen_` prefix and the last 4 characters.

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

*(next release)* `keenable doctor` runs local and remote health checks and reports each as ok (✓), warn (⚠) or fail (✗), with the fix:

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

The text goes to stderr. `--json` prints one line on stdout instead: `{"ok": bool, "checks": [{"name", "status", "message", "fix"?}, ...]}`, where `status` is `ok`, `warn` or `fail`, `fix` appears only on a warning or failure, and `mcp_clients` also has `clients: [{"name", "flag", "configured", "issues"}]`. The exit code is 1 when any check failed, else 0 (warnings don't count). `doctor` changes nothing: it writes no config (not even the update-check cache), and neither starts nor stops the daemon. It takes `--api-key` and `KEENABLE_API_KEY` like `status`, and never sends the saved key to another API address. An invalid `KEENABLE_API_URL` is a failed `api_url` check, and the checks that need the API are skipped.

### Use with coding agents: agent skills *(next release)*

The [`skills/`](skills/) folder holds [Agent Skills](https://agentskills.io) that teach coding agents to search and read the web with `keenable search` and `keenable fetch`:

| Skill | What it does |
|---|---|
| `keenable` | Router for any live-web task: picks the skill below, and holds install, login, cost and error rules |
| `keenable-search` | Web search (`keenable search`): current facts, news, versions, prices, error messages, sources, narrowed by site and date |
| `keenable-fetch` | Page reading (`keenable fetch`): a URL the user gives or a search result, as markdown, with `--prompt`, live reads and several URLs per call |
| `keenable-research` | Multi-source research with a cited report: splits the question, searches in parallel, reads and cross-checks sources |
| `keenable-docs-lookup` | Reads current official docs, changelogs and release notes before writing code against a library or API |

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
keenable configure-mcp --all --yes --verify   # Configure, then check that a search works (next release)
keenable configure-mcp --claude-code --keep-builtin-tools   # Add Keenable, keep WebSearch/WebFetch on (next release)
keenable reset --all                    # Remove Keenable from all clients
```

`configure-mcp` and `reset` ask before they change a client's config. `--yes` skips the question; so does `KEENABLE_YES=1` in the environment (next release). It does not cover `keenable monitors delete`, which only an explicit `--yes` skips. `KEENABLE_YES` applies in a terminal too, so set it only where nobody should be asked. Without a terminal on stdin and without either, `configure-mcp` and `reset` stop with exit code 1 instead of changing your clients' configs; the one exception is `configure-mcp` after you chose "Proceed and don't ask again" at its prompt, which it remembers (`reset` always asks).

*(next release)* Before it changes anything, `configure-mcp` lists each client with the files it writes, and each project `.claude/settings.local.json` (under `~/dev`, `~/projects`, `~/src`, `~/repos`, `~/work`, `~/code` and `~`) whose allow list loses `WebSearch` / `WebFetch`. It prints that list under `--yes` too. Every file it or `reset` changes gets a line in `~/.keenable/changes.jsonl`: the time, command, client, file, and each key added or removed with its previous value (MCP entries by name only, since they can hold your key). `reset` puts back the allow entries `configure-mcp` removed. A file that is gone is skipped with a warning; one that can't be read or parsed makes `reset` exit 1, and the next `reset` retries it. A file `configure-mcp` fails to write (such as `~/.claude/settings.json`) makes it exit 1.

By default, for Claude Code and OpenCode, `configure-mcp` also turns off the built-in search tools (`WebSearch` / `WebFetch`, OpenCode's `websearch`). *(next release)* `--keep-builtin-tools` adds Keenable and leaves them, and every allow list, alone; status mode then shows "Built-in search tools kept on" instead of an issue.

*(next release)* Run inside Claude Code (`CLAUDECODE=1`), a `configure-mcp` or `reset` run that would change Claude Code's own tool permissions needs `--yes` on the command line, or an answer at the prompt. `reset` lists those permission changes before it asks. `KEENABLE_YES` and "don't ask again" don't count for that run, so an agent can't approve changes to its own tools: it has to ask you first.

Supported clients: Claude Code, Cursor, Devin Desktop (`--devin`, writes `~/.config/devin/mcp_config.json`), Windsurf (`--windsurf`, writes the legacy `~/.codeium/windsurf/mcp_config.json`), Codex, OpenCode.

*(next release)* `--verify` runs one search (`"keenable"`, 1 result) against `https://api.keenable.ai`, the API client configs point at, with the key they get (keyless without one), and prints `Verify: search ok (87 ms)`. A failed search prints the error and its fix, and `configure-mcp` exits 1. `keenable configure-mcp --verify` without client flags checks without configuring anything, with the keys the configured clients hold: one search per distinct key, labeled with the clients that send it (`Verify (Cursor): search ok (87 ms)`; keys are never shown), so a revoked key in any client fails the check with the `keenable login` fix. A client whose entry points at another server, or whose config can't be read, fails the check without its key being sent anywhere. With no client configured, it uses the stored key, the one `configure-mcp` would give them.

### Settings

```bash
keenable config                                   # Show all settings
keenable config set default_search_mode realtime  # Mode when --mode isn't given
keenable config set forced_search_mode pro        # Mode for every search, even with --mode (a different --mode warns on stderr)
keenable config get default_search_mode
keenable config unset default_search_mode
keenable config unset skip_setup_confirmation    # Ask again before configure-mcp changes client configs
```

`skip_setup_confirmation` (`true` / `false`, next release) is what "Proceed and don't ask again" at the `configure-mcp` prompt saves.

Settings live in `~/.keenable/config.json`. An unknown key or a value that isn't allowed is a usage error, exit code 2 (next release; 0.6.1 and older exit 1).

### Behind a proxy

The CLI honors `HTTPS_PROXY` / `HTTP_PROXY` / `NO_PROXY`. It trusts its bundled Mozilla roots plus the OS certificate store; when `SSL_CERT_FILE` or `SSL_CERT_DIR` is set, those replace the OS store. A TLS-intercepting proxy works once its CA is in that bundle:

```bash
export HTTPS_PROXY=http://proxy.internal:3128
export SSL_CERT_FILE=/etc/ssl/certs/ca-bundle-with-proxy-ca.pem
keenable search "query"
```

The background daemon (macOS/Linux) exits after 5 minutes idle. It restarts on its own when the proxy or certificate variables change, so there is nothing to do after changing them. Commands run with `--api-key`, `KEENABLE_API_KEY` or `-v` skip the daemon.

An empty `--api-key` value (for example `--api-key "$UNSET_VAR"`) is an error with exit code 1 on `search`, `fetch` and `login`, so a missing key never silently turns into an anonymous request or replaces your saved key. An empty `KEENABLE_API_KEY` is ignored with a warning on stderr.

### Docs from the terminal *(next release)*

```bash
keenable docs                                     # Open the CLI reference in your browser
keenable docs fetch                               # Open the fetch section
keenable docs errors invalid_api_key              # Open one error code's section
keenable docs errors invalid_api_key --print      # Print the URL instead (scripts, agents)
```

`keenable docs` opens the page when stdout is a terminal. With `--print`, or when stdout is piped, it prints only the URL on stdout. Topics: `cli` (the default), `install`, `login`, `mcp`, `search`, `fetch`, `monitors`, `config`, `status`, `session`, `errors`, `exit-codes`, `update`, `proxy`, `api-url`, `api`, `rate-limits`; an unknown topic exits 2 and lists them. An error code this CLI doesn't know still gets a link, with a warning on stderr.

## Updating

The CLI checks for updates automatically (once per hour). To update manually:

```bash
keenable update                                        # Installer-script installs
brew update && brew upgrade keenable-cli               # Homebrew
```

To see whether a newer version exists without installing anything:

```bash
keenable update --check                                # Current and latest version, and how to update
keenable update --check --json                         # The same as one-line JSON (for scripts)
```

`--check` also says how this binary was installed (`installer`, `homebrew` or
`other`) and which command updates it. It exits 0 whether or not an update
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
