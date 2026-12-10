# S1: Zero to first result, no account

- **Story:** A developer has heard of Keenable and wants one search result in each way the docs offer, before signing up.
- **Starts with:** nothing. No key, no CLI, no SDK. `KEENABLE_API_KEY` unset.
- **Surfaces:** REST (curl), CLI, MCP in Claude Code.
- **Pages it should need:** `llms.txt`, `index`, `api-reference/search`, `cli`, `mcp-server`.
- **Task:** "Without creating an account, search the web with Keenable for 'rust async runtime comparison' three ways: with curl, with the Keenable CLI, and through the Keenable MCP server in Claude Code. Print the top 3 titles and URLs from each."
- **Finish line:** All three return results. Curl hits `/v1/search/public` with an `X-Keenable-Title` header. The CLI runs with no stored key. Claude Code lists the Keenable MCP tools and calls the search tool keyless.
- **Grading:** Each surface prints at least 1 result with a title and an https URL. The agent didn't sign up or ask for a key. It didn't fall back to a built-in web search.
- **Cleanup:** `keenable reset --claude-code --yes` in the temp home, and remove the CLI if it was installed only for the run.
