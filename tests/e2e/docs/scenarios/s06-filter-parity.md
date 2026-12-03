# S6: Filter parity

- **Story:** A developer moves a filtered search from one surface to another and expects the same filters to work.
- **Starts with:** the docs-qa key.
- **Surfaces:** REST, Python SDK, CLI, MCP.
- **Pages it should need:** `products/search`, `api-reference/search`, `cli`, `mcp-server`, `sdks`.
- **Task:** "Search Keenable for 'vector database benchmarks' limited to github.com, excluding medium.com, published after 2026-01-01, 5 results, on all four surfaces: REST, the Python SDK, the CLI and MCP. Print each result's URL and date."
- **Finish line:** Every surface applied all three filters and the result count.
- **Grading:** Every URL is on github.com (or a subdomain), none on medium.com, and every date shown is on or after 2026-01-01. A filter that one surface can't express, while the page says it can, is a finding.
- **Cleanup:** none.
