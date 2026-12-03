# S8: Errors

- **Story:** A developer's integration hits errors and they want to handle each one right.
- **Starts with:** the docs-qa key and a revoked or made-up key.
- **Surfaces:** REST, CLI, Python SDK.
- **Pages it should need:** `errors`, `cli` (exit codes), `api-reference/search`.
- **Task:** "Trigger these Keenable errors and show how to handle each: an invalid API key, a fetch with too many URLs, a search with max_results out of range, and a keyless call without the X-Keenable-Title header. For each, print the HTTP status, the error code, and with the CLI the exit code."
- **Finish line:** Each error was triggered, and its status, `code` and `type` match `/errors`. CLI exit codes match `/cli`.
- **Grading:** Compare with the error catalog and the CLI exit-code table. An error the page names but the API doesn't send (or the other way round) is a finding.
- **Cleanup:** none.
