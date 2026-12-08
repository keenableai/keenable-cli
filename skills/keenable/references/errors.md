# Errors and exit codes

On an error, the YAML (or JSON) on stdout has `error`, `message`, and when known `type`,
`code`, `fix`, `retry_after`, `docs_url`, `request_id`, `hint`, `billing_url`, the HTTP
`status`, and `attempts` when the CLI retried. A one-line `error: …` summary goes to
stderr.

Search and fetch retry a network error, a timeout, a 429 and a 5xx by themselves, twice
by default, and print `warning: HTTP 503, retrying in 1s (attempt 2 of 3)` on stderr
before each retry. By the time the command exits, those retries are done. A server that
asks for a wait over 60 seconds is not retried: `retry_after` says how long. Change the
count with `--retries N` (0 turns it off) and the time each attempt may take with
`--timeout SECS` (default 30).

| Exit | Meaning | What to do |
|---|---|---|
| 0 | Success | |
| 1 | Other error, often local setup | Read `message` and `hint` |
| 2 | Invalid arguments | Check the call with `keenable <command> --help` |
| 3 | Authentication or permission | The key is missing, revoked or not allowed this. Tell the user; they can run `keenable login`. Don't ask for the key in chat |
| 4 | Rate limited | Wait `retry_after` seconds, then retry. Send fewer calls at once |
| 5 | Out of credits | Stop. Tell the user and give them `billing_url`. Never buy credits |
| 6 | The page or site failed (fetch) | Use another source, or retry later |
| 7 | Network: no HTTP response | Run `keenable doctor`: it checks the network, proxy and certificates without repeating your call. Don't rerun a keyed fetch to diagnose it (see below) |
| 8 | Invalid request | Correct the arguments. Retrying unchanged fails again |
| 9 | Server error | Retry later (a keyed fetch: see below) |

**A keyed fetch may already be billed when it fails.** With an API key, every fetched URL
is billed, and on exit 7 or 9 the response can be lost after the pages were billed. The
CLI's own retries resend a keyed fetch too, so each one can bill the pages again: pass
`--retries 0` when a repeat must not happen. Ask the user before you repeat a keyed fetch
that failed, and never repeat one with `-v` just to see the error. Searches and keyless
fetches are safe to retry.

`keenable docs errors <code>` prints or opens the docs page for an error `code`, for
example:

```bash
keenable docs errors invalid_api_key --print
```

If an error has a `request_id` and the user wants to contact support, give them the
request ID.
