# Errors and exit codes

On an error, the YAML (or JSON) on stdout has `error`, `message`, and when known `type`,
`code`, `fix`, `retry_after`, `docs_url`, `request_id`, `hint` and `billing_url`. A
one-line `error: …` summary goes to stderr.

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
is billed, and on exit 7 or 9 the response can be lost after the pages were billed. Ask
the user before you repeat a keyed fetch, and never repeat one with `-v` just to see the
error. Searches and keyless fetches are safe to retry.

`keenable docs errors <code>` prints or opens the docs page for an error `code`, for
example:

```bash
keenable docs errors invalid_api_key --print
```

If an error has a `request_id` and the user wants to contact support, give them the
request ID.
