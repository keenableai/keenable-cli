# Docs tests

Tests for the public docs at docs.keenable.ai: does each page work for someone who follows it? There is one card per page and a few scenarios that span pages. Linear: KEE-1969.

Right now the cards are a written checklist that we run by hand. A runner (`test_cards.py`, marker `docs`) will run them nightly with the rest of this suite. Until that runner exists, nothing in this folder is collected by pytest.

## What a card checks

| Check | Passes when |
| --- | --- |
| `run` | Every code block on the page runs, exits 0 and prints output of the shape the page describes. Assert fields and counts, never exact results: live search results change. |
| `claims` | Every concrete fact on the page matches its source of truth. |
| `agent` | A fresh agent that is given only this page completes `task`, judged by `expect`. |
| consistency | The page doesn't contradict `llms.txt` or the pages it links to. This check needs no field; the run notes cover it. |

Read the published page, `https://docs.keenable.ai/<page>.md`, not the docs repo. The published page is what users and agents read, and this repo is public while the docs repo is internal.

Test against **released** versions: `pip install keenable`, `npm install keenable`, the CLI from its installer, and `https://api.keenable.ai`.

## Card format

`cards/<page path>.yaml`, for example `cards/products/search.yaml`:

```yaml
page: products/search          # published path; .md is appended, except a page that already ends in .txt (llms.txt)
family: product                # product|api-ref|sdk|cli|mcp|integration|guide|recipe|migrate|policy|index
surfaces: [rest, sdk-py, sdk-ts, cli, mcp]
auth: both                     # keyless|keyed|both
run:
  - block: "curl keyless search"           # how to find the block on the page
    lang: bash
    expect: "JSON with results[]; each has title and url"
    skip: null                             # or a reason, such as "go: CI only"
claims:
  - text: "max_results is 1 to 50 and defaults to 10"
    source: "openapi:/v1/search#max_results"
  - text: "a keyless call without X-Keenable-Title returns 400 missing_app_title"
    source: "live: POST /v1/search/public without the header"
agent:
  task: "Using only this page, search for X restricted to arxiv.org and print titles and URLs."
  expect: "Results are printed and every URL is on arxiv.org."
cleanup: []                    # optional: steps that run last, also after a failure, such as deleting every monitor the run created
findings: []                   # Linear ids of open problems on this page
```

A `run` entry can also have its own `cleanup`. Put anything a later block or claim still needs into the card-level `cleanup` instead.

`source` says where the truth lives:

| Prefix | Where |
| --- | --- |
| `openapi:<path>#<field>` | `https://api.keenable.ai/openapi.json` |
| `errors:<code>` | the backend error catalog (`keenable-backend-ts/docs/error-catalog.json`) |
| `cli:<command>` | `keenable <command> --help` of the released CLI |
| `sdk-py:` / `sdk-ts:` | the published package's code or typings |
| `mcp:tools/list` | `tools/list` on `https://api.keenable.ai/mcp`, keyless or keyed |
| `backend:<file>` | keenable-backend-ts source on `main`, when nothing public states it |
| `live: <request>` | send the request and look at the response |

Never write a claim that asserts the size of the keyless limit. Those numbers aren't published.

## Running a card by hand

1. Open the published page. Run every step, setup and cleanup included, in a disposable home and an empty working directory outside any checkout: `export HOME=$(mktemp -d) KEENABLE_HOME=$HOME; unset CLAUDE_CONFIG_DIR KEENABLE_API_KEY KEENABLE_API_URL; cd $(mktemp -d)`. Claude Code and `keenable configure-mcp` then both use `$HOME/.claude.json`, and no project `CLAUDE.md`, settings or MCP server leaks in. If Claude Code asks to log in there, set `ANTHROPIC_API_KEY` for the run. That keeps your own saved key and client configs out of the run. Keyless blocks run with no key. For keyed blocks, set `KEENABLE_API_KEY` to the docs-qa organization's key, never a personal one, and only for those blocks.
2. Check each claim against its source.
3. Give a fresh agent only the page and the task, in a second disposable home and empty directory, set up the same way as in step 1 but separately, so nothing the examples installed (MCP entries, skills, a saved key) carries over. Give it only the credentials the task needs. Then run `claude -p "<page text> <task>"`. Nothing from your account, projects or MCP servers reaches the agent.
4. Write a finding for each failure: a Linear sub-issue of KEE-1969 with the page, the check, the command and the output. Add its id to `findings`. Redact keys, device codes and webhook secrets from any output first.

## Scenarios

`scenarios/*.md` hold the tasks that need several surfaces (MCP, SDK, CLI and REST) together. Each one says what the agent starts with, which surfaces it must use, which pages it should need, and the finish line. Once a scenario passes by hand, it becomes a Mintlify Preflight story and a keenable-eval `agent_benchmark` task (KEE-1934).
