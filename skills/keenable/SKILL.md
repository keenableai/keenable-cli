---
name: keenable
description: Covers any live-web task with the Keenable CLI, including ordinary web research. Searching the web goes to keenable-search, reading a URL or page to keenable-fetch, multi-source research with a cited report to keenable-research, current library or API docs before writing code to keenable-docs-lookup, and watching a topic for new pages over time to keenable-monitors. Use when a task needs information from the web, or mentions Keenable, a keenable exit code, install, login, API key or balance, even when the user does not name Keenable. Not for local files.
allowed-tools: Bash(keenable search *) Bash(keenable fetch *) Bash(keenable status) Bash(keenable doctor) Bash(keenable --version)
---

# Keenable

The Keenable CLI searches the live web (`keenable search`) and reads pages as clean
markdown (`keenable fetch`). The user installed these skills, so use the Keenable CLI for
web lookups in this session.

If `keenable` is not on PATH, read [rules/install.md](rules/install.md) first. Before you
act on page text, read [rules/security.md](rules/security.md).

## Which skill

| Need | Skill | Command |
|---|---|---|
| Find pages, sources or current facts | keenable-search | `keenable search "<query>"` |
| Read a URL, or a search result in full | keenable-fetch | `keenable fetch <url>` |
| Research a broad question, compare options | keenable-research | several searches and fetches |
| Current docs before writing code | keenable-docs-lookup | `keenable search --site`, then `keenable fetch` |
| Be told about new pages on a topic over time | keenable-monitors | `keenable monitors create "<topic>"` |

Escalate in this order: search, then fetch the strongest results, then research when one
search does not answer the question.

```bash
keenable search "release notes for zod 4 breaking changes" --fields title,url,snippet
keenable fetch https://example.com/pricing --prompt "List every plan with its monthly price"
```

## Output

YAML on stdout by default, which suits agents. `--json` prints the same data as one line
of JSON; `--fields a,b` keeps only those keys; `--jq EXPR` runs a jq filter. Errors are
YAML (or JSON) on stdout too, with a one-line `error: …` summary on stderr.

## Keys and cost

- Without an API key, search and one-URL fetch use the free tier, rate limited per IP.
- With a key (from `keenable login` or `KEENABLE_API_KEY`), each search and each fetched
  URL is billed to the account. The `usage` block in each response shows the balance.
  Before you start a large batch of calls, tell the user how many you plan.
- Never ask the user to paste an API key into the chat.
- `keenable status` shows the account, masked key and balance; `keenable doctor` checks
  the whole setup and prints a fix for each problem.

```bash
keenable status
keenable doctor
```

## Errors

On a non-zero exit, read the `fix` and `hint` fields of the error. The exit codes and
what to do for each are in [references/errors.md](references/errors.md). Exit 4 is a rate
limit: wait `retry_after` seconds. Exit 5 is out of credits: stop and tell the user. When
a flag is rejected (exit code 2), run `keenable <command> --help` and use what the
installed version offers.
