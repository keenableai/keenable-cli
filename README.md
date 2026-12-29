# Keenable CLI

[![Latest release](https://img.shields.io/github/v/release/keenableai/keenable-cli)](https://github.com/keenableai/keenable-cli/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

**Web search for AI agents, from your terminal.** Search the web, read any page as clean
markdown, and give Claude Code, Codex, Grok Build and other agents the same tools with one command.
No account or API key needed to start.

```bash
brew install keenableai/tap/keenable-cli          # macOS and Linux; other ways below

keenable search "rust async patterns" -p          # search the web
keenable fetch https://docs.keenable.ai/cli -p    # read a page as clean markdown
keenable configure-mcp --all                      # add Keenable to your coding agents
```

[Install](#installation) · [Coding agents](#use-it-with-your-coding-agent) · [Commands](#commands) · [Docs](https://docs.keenable.ai/cli) · [Pricing](https://docs.keenable.ai/pricing)

## What you get back

Results are YAML by default, so an agent or a script can read them. Add `-p` for a readable
view, or `--json` for JSON.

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

## Installation

**Homebrew (macOS and Linux):**

```bash
brew install keenableai/tap/keenable-cli
```

If Homebrew on Linux stops with `No developer tools installed`, install a compiler first (on Debian
or Ubuntu: `sudo apt-get install build-essential`), or use the shell script below.

**npm (macOS, Linux and Windows; needs Node.js):**

```bash
npm install -g @keenable/cli
```

Or run it without installing: `npx @keenable/cli search "rust async patterns" -p`. (`npm install
keenable` is the TypeScript SDK, not the CLI.)

**Shell script (macOS and Linux):**

```bash
sh -c 's=$(curl --proto "=https" --tlsv1.2 -LsSf https://github.com/keenableai/keenable-cli/releases/latest/download/keenable-cli-installer.sh) && printf %s "$s" | sh'
```

**PowerShell (Windows):**

```powershell
irm https://github.com/keenableai/keenable-cli/releases/latest/download/keenable-cli-installer.ps1 | iex
```

**From source:**

```bash
cargo install --git https://github.com/keenableai/keenable-cli
```

`keenable update --check` shows whether a newer version is out and how to get it. There are also
[shell completions](https://github.com/keenableai/keenable-cli/blob/main/docs/reference.md#shell-completions) and [man pages](https://github.com/keenableai/keenable-cli/blob/main/docs/reference.md#man-pages).

## Use it with your coding agent

**Over MCP.** This adds the [Keenable MCP server](https://github.com/keenableai/keenable-mcp) to
every client it finds among Claude Code, Codex, Grok Build (formerly Cursor), OpenCode, Devin
Desktop and Windsurf:

```bash
keenable configure-mcp --all
```

It lists every change and, by default, asks before making it (`keenable configure-mcp` alone only
shows which clients are set up). It also turns off the built-in web search in
Claude Code and OpenCode so the agent uses Keenable; add `--keep-builtin-tools` to leave it on.
`keenable reset --all` undoes the setup.

**As agent skills.** These teach the agent to run `keenable search` and `keenable fetch` itself,
with no MCP server:

```bash
keenable setup skills                    # skills that match your installed CLI
npx skills add keenableai/keenable-cli   # the same skills, through skills.sh
```

More: [MCP setup](https://github.com/keenableai/keenable-cli/blob/main/docs/reference.md#mcp-setup) · [Agent skills](https://github.com/keenableai/keenable-cli/blob/main/docs/reference.md#use-with-coding-agents-agent-skills)

## Commands

| Command | What it does |
|---|---|
| [`keenable search`](https://github.com/keenableai/keenable-cli/blob/main/docs/reference.md#search) | Search the web, with filters for site, date and excluded domains |
| [`keenable fetch`](https://github.com/keenableai/keenable-cli/blob/main/docs/reference.md#fetch) | Read pages as markdown, or pull out only what a `--prompt` or JSON `--schema` asks for |
| [`keenable monitors`](https://github.com/keenableai/keenable-cli/blob/main/docs/reference.md#monitors) | Watch the web for news about a topic, delivered to a webhook or read from the terminal |
| [`keenable configure-mcp`](https://github.com/keenableai/keenable-cli/blob/main/docs/reference.md#mcp-setup) | Add Keenable to your AI clients |
| [`keenable setup skills`](https://github.com/keenableai/keenable-cli/blob/main/docs/reference.md#use-with-coding-agents-agent-skills) | Install the agent skills |
| [`keenable login`](https://github.com/keenableai/keenable-cli/blob/main/docs/reference.md#authentication) | Sign in for higher rate limits and monitors |
| [`keenable status`](https://github.com/keenableai/keenable-cli/blob/main/docs/reference.md#checking-the-login-keenable-status) | Show the account, key and balance in use |
| [`keenable doctor`](https://github.com/keenableai/keenable-cli/blob/main/docs/reference.md#checking-the-setup-keenable-doctor) | Check the network, key and client setup, with a fix for each problem |
| [`keenable feedback`](https://github.com/keenableai/keenable-cli/blob/main/docs/reference.md#feedback) | Tell Keenable whether a result helped |

A few things to try:

```bash
keenable search "AI news" --site techcrunch.com --published-after 2026-12-01 -p
keenable search "rust async" --jq '.results[].url'                     # one URL per line, no jq needed
keenable fetch https://docs.keenable.ai/pricing --prompt "List every plan and its price"
```

To follow a topic over time, create a monitor (needs `keenable login`). It runs until you pause or
delete it, and each delivery with results is [billed](https://docs.keenable.ai/pricing):

```bash
keenable monitors create "OpenSSL CVEs" --live
```

To stop it, run `keenable monitors pause mon_123` with the `id` that `create` printed.

In scripts, the [exit code](https://github.com/keenableai/keenable-cli/blob/main/docs/reference.md#errors-and-exit-codes-in-scripts) says what went
wrong: rate limited, out of credits, page not found, and so on.

Full reference: [docs.keenable.ai/cli](https://docs.keenable.ai/cli),
[docs/reference.md](https://github.com/keenableai/keenable-cli/blob/main/docs/reference.md) or `keenable <command> --help`.

## What it costs

Search and single-page fetch are free without an account, with a rate limit per IP address. Run
`keenable login` for a higher limit and a free monthly allowance; monitors need it too. See
[pricing](https://docs.keenable.ai/pricing) and [rate limits](https://docs.keenable.ai/rate-limits).

## More from Keenable

[Keenable](https://keenable.ai) is a web search engine built for AI agents. Building an app? Use
the [SDKs](https://github.com/keenableai/keenable-sdk). Connecting an agent without the CLI? Use
the [MCP server](https://github.com/keenableai/keenable-mcp). Agents can find every docs page in
[llms.txt](https://docs.keenable.ai/llms.txt).

## Help and contributing

- Bugs and feature requests: [open an issue](https://github.com/keenableai/keenable-cli/issues/new/choose)
- Account, billing or API questions: support@keenable.ai
- Security: see [SECURITY.md](SECURITY.md)
- Releases: [CHANGELOG.md](CHANGELOG.md), and [@KeenableAI on X](https://x.com/KeenableAI) for news

Pull requests are welcome, from a typo fix to a new flag. Start with a
[good first issue](https://github.com/keenableai/keenable-cli/issues?q=is%3Aopen+label%3A%22good+first+issue%22);
[CONTRIBUTING.md](CONTRIBUTING.md) has the setup.

## License

[MIT](LICENSE)
