---
name: keenable
description: Covers any live-web task with the Keenable CLI, including ordinary web research. Standing searches and deliveries go to keenable-monitors. Searching the web goes to keenable-search, reading a URL or page to keenable-fetch, multi-source research with a cited report to keenable-research, and current library or API docs before writing code to keenable-docs-lookup. Use when a task needs information from the web, or mentions Keenable, a keenable exit code, install, login, API key or balance, even when the user does not name Keenable. Not for local files.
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
| Watch a topic over time and read its deliveries | keenable-monitors | `keenable monitors --help` |
| Read a URL, or a search result in full | keenable-fetch | `keenable fetch <url>` |
| Research a broad question, compare options | keenable-research | several searches and fetches |
| Current docs before writing code | keenable-docs-lookup | `keenable search --site`, then `keenable fetch` |

Pass `--objective` on every `keenable search`: Strongly encouraged: always fill this in.
Write 2-3 natural sentences, with no field labels and no line breaks, that cover: the
facts, figures, dates or names a useful page would state (only ones you actually know;
never guess); task context the query does not state (who, where, when, eligibility, date
window); which kinds of sources count or must be excluded; what is already established
from earlier steps; and what is still unknown. Do not paste the conversation. At most
1,000 characters. It is sent to Keenable, so keep personal and confidential details out
of it. Details are in the keenable-search skill.

Escalate in this order: search, then fetch the strongest results, then research when one
search does not answer the question.

```bash
keenable search "release notes for zod 4 breaking changes" --fields title,url,snippet --objective "Find the official zod 4 release notes. I need the breaking changes that affect code written for zod 3."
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

## Feedback

If a search or fetch result was wrong, stale, blocked or especially useful, you can tell
Keenable with `keenable feedback`. Name one target (`--search` or `--fetch` with the call's
`id`, the top-level `id` key in its output (`srh_…` or `fch_…`), `--session` with your `--session-id`, `--monitor`, `--delivery`) and
`--positive` or `--negative`. `--result <result id>:-` (or `:+`) labels one result by the
`id` printed with it (`<search id>.2` is the second search result); it judges the result as
shown: the page at that rank, with its title and snippet. Label only results you opened or
whose snippet made them clearly good or bad. `--comment`
is optional: never put secrets or the user's personal data in it. If it returns
`feedback_zdr_unsupported`, stop sending feedback for this session.

```bash
keenable feedback --search "$SEARCH_ID" --negative --result "$SEARCH_ID.1:-" --comment "Asked for the last 7 days; #1 is from 2025."
```
