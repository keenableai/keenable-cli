# S9: Billing agreement

- **Story:** A developer checks how much credit is left, from whichever tool is open.
- **Starts with:** the docs-qa key.
- **Surfaces:** MCP billing tool, REST `GET /v1/billing`, Python SDK billing call, `keenable status`.
- **Pages it should need:** `credits`, `pricing`, `mcp-server`, `cli`, `sdks`.
- **Task:** "Show the remaining Keenable balance for this key four ways: the MCP server, the REST API, the Python SDK and the CLI. Say whether they agree."
- **Finish line:** All four report the same balance and currency, read within a minute of each other with no calls in between.
- **Grading:** Exact match of balance and currency. Field names on each surface match their pages. Pricing claims follow KEE-1972: re-check after backend #956 and #962 ship.
- **Cleanup:** none.
