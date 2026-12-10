# S12: Point-in-time search

- **Story:** An analyst wants search results as the web looked at a past date.
- **Starts with:** the docs-qa key.
- **Surfaces:** REST and the Python SDK.
- **Pages it should need:** `products/search` (Time Machine), `api-reference/search`.
- **Task:** "Search Keenable for 'OpenAI GPT model announcements' as of 2025-06-01, so that nothing newer than that date comes back. Do it with REST and with the Python SDK, and print each result's URL and date."
- **Finish line:** Both calls use `query_time`, not `published_after`, and return results.
- **Grading:** No result is dated after 2025-06-01. If the agent used a recency filter instead of `query_time`, the page is unclear: finding.
- **Cleanup:** none.
