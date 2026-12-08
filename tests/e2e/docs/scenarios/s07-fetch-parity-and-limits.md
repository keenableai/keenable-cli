# S7: Fetch parity and limits

- **Story:** A developer reads pages through Keenable and relies on the documented limits.
- **Starts with:** keyless first, then the docs-qa key.
- **Surfaces:** REST, Python SDK, CLI, MCP.
- **Pages it should need:** `products/fetch`, `api-reference/fetch-post`, `cli`, `mcp-server`.
- **Task:** "Using Keenable fetch: (1) without a key, fetch https://example.com as markdown with at most 500 characters; (2) without a key, fetch https://example.com and https://example.org in one call, on every surface; (3) with the key, fetch 3 URLs in one call with a prompt that extracts the page title; (4) with the key, fetch https://example.com live from the source instead of the indexed copy. Do each on REST, the SDK, the CLI and MCP where the docs say it's supported."
- **Finish line:** Each limit and option behaves as the pages say on each surface: max characters, keyless and keyed URL counts per call, prompt, live read (`max_age_hours: 0`).
- **Grading:** Output length is within the limit. The keyless two-URL call works on REST and MCP, which take up to 10 URLs keyless since 24 November. The CLI takes it too (from the release after 0.12.0; 0.12.0 and older exit 2 with `API key required`), and `/cli` must say which versions do: a CLI that lags the API is a finding for the CLI, and a page that doesn't say it is a finding for the docs. The URL limits match the pages for REST, CLI and MCP. Never assert a keyless rate-limit number.
- **Cleanup:** none. Keyed fetches bill the docs-qa org.
