# S3: Research assistant in Python

- **Story:** A developer builds a small Python script that answers a question from the web with sources.
- **Starts with:** the docs-qa key in `KEENABLE_API_KEY`, Python 3.10+, an empty venv.
- **Surfaces:** Python SDK search and fetch (with `prompt`), then the same question through MCP.
- **Pages it should need:** `sdks` (Python), `products/search`, `products/fetch`, `mcp-server`.
- **Task:** "Write a Python script with the Keenable SDK that answers 'What changed in Python 3.13's free-threaded build?': search, fetch the top 3 results with a prompt that extracts the answer, and print the answer with its source URLs. Then answer the same question through the Keenable MCP server and compare the sources."
- **Finish line:** The script runs with `pip install keenable` (released) and prints an answer plus URLs. The MCP answer cites URLs too.
- **Grading:** The script uses only SDK calls named on the pages, and every one exists in the released package. The sources overlap or the agent explains why they don't. Any SDK method missing from the release is a finding (docs ahead of SDK).
- **Cleanup:** none.
