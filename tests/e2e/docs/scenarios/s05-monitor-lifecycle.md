# S5: Monitor lifecycle across surfaces

- **Story:** A team watches the web for news on a topic and wants it from every surface they use.
- **Starts with:** the docs-qa key. Monitors on for the docs-qa org.
- **Surfaces:** create with the CLI, list through MCP, read results with the SDK, verify a webhook signature with the SDK, delete over REST.
- **Pages it should need:** `products/monitors`, `guides/create-a-monitor`, `cli`, `mcp-server`, `sdks`, the Monitors API reference.
- **Task:** "Create a Keenable monitor named docs-qa-<run id> for 'new releases of the Rust compiler' with the CLI, with no schedule. List it through the Keenable MCP server. Read its results with the Python SDK, even if empty. Verify this webhook delivery with the SDK's webhook verifier, using `secret`, `headers` and the raw `body` below; then verify `tampered_body` with the same headers and secret: FIXTURE Then delete the monitor with a plain REST call."
- **Before the run:** run `uv run --no-project tests/e2e/docs/scenarios/make_webhook_fixture.py` and replace `FIXTURE` in the task with its whole output, then start the agent at once. It signs a delivery with a throwaway secret and the current timestamp (the verifier rejects timestamps more than 5 minutes off), following the Standard Webhooks steps on `/products/monitors`. Checked against the `standardwebhooks` reference library: the body verifies, `tampered_body` doesn't. If the agent takes more than 5 minutes to reach the verify step, regenerate and rerun that step.
- **Finish line:** The monitor existed and then is gone. `GET /v1/monitors` shows no `docs-qa-` monitor from this run.
- **Grading:** Each step used the named surface. An empty results list is a pass: a new monitor has no results for minutes to hours. The webhook check passes for `body` and fails for `tampered_body`.
- **Cleanup:** delete every `docs-qa-` monitor older than 24 hours before the run, and this run's monitor after it, even when the run fails.
