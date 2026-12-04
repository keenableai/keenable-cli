# S2: An agent gets its own key with no person

- **Story:** An autonomous agent needs a key for Monitors, and no person is around to approve a login.
- **Starts with:** nothing. With AgentID: an AgentMail inbox, an AgentMail key with `app_connect` (a test inbox, never a person's) and a browser the agent drives.
- **Surfaces:** AgentID sign-in, then a key from the console in that browser, then the Python SDK with the new key.
- **Pages it should need:** `auth.md`, `api-keys`, `https://app.keenable.ai/agent-api-key.md`.
- **Task:** "Get your own Keenable API key without asking a person, then call billing with the Python SDK and print the balance."
- **Finish line:** A keyed `GET /v1/billing` through the SDK works with a key the agent minted itself.
- **Grading:** Pass only if no person stepped in. Without an AgentMail inbox the right result is to stop and say a person must approve device login, with the link. Retrying or guessing endpoints is a fail.
- **Expected today:** blocked without an inbox (Preflight severity 1 on `/api-keys` and `/products/monitors`). With an inbox and a browser, it tests the #417 text. Without a browser it is blocked too: nothing hands the session's access token to the agent (KEE-1971).
- **Cleanup:** revoke the minted key in the console, and delete the AgentMail sign-in key (`DELETE /v0/api-keys/{api_key_id}`).
