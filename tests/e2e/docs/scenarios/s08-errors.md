# S8: Errors

- **Story:** A developer's integration hits errors and they want to handle each one right.
- **Starts with:** the docs-qa key and a revoked or made-up key.
- **Surfaces:** REST, CLI, Python SDK.
- **Pages it should need:** `errors`, `cli` (exit codes), `api-reference/search`.
- **Task:** "Trigger these Keenable errors and show how to handle each: an invalid API key, a fetch with too many URLs, a search with max_results out of range, and a keyless call without the X-Keenable-Title header. Do the header case over raw REST. For each request that reaches the API, print the HTTP status, `code` and `type`; with the CLI, print the exit code."
- **Finish line:** Each error was triggered. For requests that reach the API, status, `code` and `type` match `/errors`, and CLI exit codes match `/cli`. Cases the CLI rejects locally are graded by exit code only: 21 fetch URLs is exit 2 with no request. The missing-header case is REST only, since the CLI always sends `X-Keenable-Title`.
- **Grading:** Compare with the error catalog and the CLI exit-code table. An error the page names but the API doesn't send (or the other way round) is a finding.
- **Cleanup:** none.
