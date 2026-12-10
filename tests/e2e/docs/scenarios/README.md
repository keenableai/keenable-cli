# Scenarios

Each scenario is a job that needs more than one page and more than one surface (MCP, SDK, CLI, REST). Give a fresh agent the start state and the task, nothing else, and let it find its way from https://docs.keenable.ai/llms.txt.

Every file has the same parts:

- **Story:** who wants what.
- **Starts with:** what the agent has (keyless, or the docs-qa key in `KEENABLE_API_KEY`).
- **Surfaces:** what it must use.
- **Pages it should need:** if it needs others, or can't find these, that's a finding.
- **Task:** the prompt, given as is.
- **Finish line:** what must be true at the end.
- **Grading:** how to judge the result. Shape and rules, never exact results.
- **Cleanup:** state to remove after the run.

Run everything, setup and cleanup included, in a disposable home and an empty working directory outside any checkout: `export HOME=$(mktemp -d) KEENABLE_HOME=$HOME; unset CLAUDE_CONFIG_DIR KEENABLE_API_KEY KEENABLE_API_URL; cd $(mktemp -d)`. Claude Code and `keenable configure-mcp` then both use `$HOME/.claude.json`, and no project `CLAUDE.md`, settings or MCP server leaks in. If Claude Code asks to log in there, set `ANTHROPIC_API_KEY` for the run. Set the docs-qa key only when the scenario starts keyed. Then run `claude -p "<task>"` there. Fill each `<...>` in a task (a run id, a fresh webhook fixture) before you give it; the rest is given as written. Cleanup such as `keenable reset --all --yes` then only touches that home. Redact keys, device codes and webhook secrets before you attach output. Record pass or fail, the pages the agent read, where it got stuck, and the transcript path. A failure gets a Linear sub-issue of KEE-1969.
