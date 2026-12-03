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

Run it with `CLAUDE_CONFIG_DIR=$(mktemp -d) claude -p "<task>"` in an empty temp directory. Record pass or fail, the pages the agent read, where it got stuck, and the transcript path. A failure gets a Linear sub-issue of KEE-1969.
