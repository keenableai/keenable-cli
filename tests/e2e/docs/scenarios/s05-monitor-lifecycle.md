# S5: Monitor lifecycle across surfaces

- **Story:** A team watches the web for news on a topic and wants it from every surface they use.
- **Starts with:** the docs-qa key. Monitors on for the docs-qa org.
- **Surfaces:** create with the CLI, list through MCP, read results with the SDK, verify a webhook signature with the SDK, delete over REST.
- **Pages it should need:** `products/monitors`, `guides/create-a-monitor`, `cli`, `mcp-server`, `sdks`, the Monitors API reference.
- **Task:** "Create a Keenable monitor named docs-qa-<run id> for 'new releases of the Rust compiler' with the CLI, with no schedule. List it through the Keenable MCP server. Read its results with the Python SDK, even if empty. Verify this webhook with the SDK's webhook verifier: <the fixture from Before the run: raw body, headers and secret>, then the same headers with one byte of the body changed. Then delete the monitor with a plain REST call."
- **Before the run:** right before the verify step, sign a fixture with a local test secret and the current timestamp, as `/products/monitors` describes (the verifier rejects timestamps older than five minutes). Paste the exact raw body, headers and secret into the task.
- **Finish line:** The monitor existed and then is gone. `GET /v1/monitors` shows no `docs-qa-` monitor from this run.
- **Grading:** Each step used the named surface. An empty results list is a pass: a new monitor has no results for minutes to hours. The webhook check passes for the fresh fixture and fails for the changed body.
- **Cleanup:** delete every `docs-qa-` monitor older than 24 hours before the run, and this run's monitor after it, even when the run fails.
