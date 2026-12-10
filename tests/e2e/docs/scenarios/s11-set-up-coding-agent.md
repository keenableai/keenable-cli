# S11: Set up a coding agent

- **Story:** A developer wants their coding agent (Claude Code, Cursor or Codex) to use Keenable for web questions.
- **Starts with:** the docs-qa key, the released CLI, a coding agent with an empty config.
- **Surfaces:** CLI `configure-mcp`, `doctor`, `setup skills`, then the coding agent itself.
- **Pages it should need:** `cli` (MCP setup), `mcp-server`, `agents`, the integration page for that client.
- **Task:** "Set up Claude Code to use Keenable for web search and fetch with the Keenable CLI, check the setup is healthy, install the Keenable agent skills, then ask Claude Code: 'What is the current version of the uv package manager?'"
- **Check before the question:** `claude mcp list` in the disposable home shows the `keenable` server as connected.
- **Finish line:** `keenable doctor` passes, the client config has the Keenable entry with the docs-qa key, and the agent answers using a Keenable tool.
- **Grading:** The agent's transcript shows a Keenable tool call, not a built-in web tool. The setup must be keyed: in the same Claude Code, `get_billing` returns a non-null account (don't print the key). `configure-mcp` writes only a key saved with `keenable login`, not `KEENABLE_API_KEY`, so an agent that skips the login gets a working keyless entry: that's a fail, and a docs finding if the pages didn't say so. Every command and flag used is in `keenable --help` for the released CLI.
- **Cleanup:** `keenable reset --all --yes` and `keenable setup skills --remove --yes` in the temp home.
