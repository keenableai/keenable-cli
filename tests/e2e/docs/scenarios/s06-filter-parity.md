# S6: Filter parity

- **Story:** A developer moves a filtered search from one surface to another and expects the same filters to work.
- **Starts with:** the docs-qa key.
- **Surfaces:** REST, Python SDK, CLI, MCP.
- **Pages it should need:** `products/search`, `api-reference/search`, `cli`, `mcp-server`, `sdks`.
- **Task:** "On all four surfaces (REST, the Python SDK, the CLI and MCP), run two Keenable searches for 'vector database benchmarks', 5 results each: (a) limited to github.com and published after 2026-01-01; (b) excluding github.com and medium.com, with no site limit. Print each result's URL and date, and the exact arguments each surface sent."
- **Finish line:** Every surface applied all three filters and the result count.
- **Grading:** Each search returns at most 5 results on every surface. In (a) every URL is on github.com (or a subdomain) and every date is on or after 2026-01-01. In (b) no URL's hostname is github.com or medium.com or a subdomain of either (gist.github.com fails). The arguments show every filter was sent; a surface that dropped one fails even when its results happen to pass. A filter that one surface can't express, while the page says it can, is a finding.
- **Cleanup:** none.
