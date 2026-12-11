---
name: keenable-monitors
description: Manages recurring web searches with the Keenable CLI and reads new deliveries. Use when someone wants to watch a topic over time, change a monitor or check what it found.
allowed-tools: Bash(keenable --version)
---

# Watch a topic

Live Monitors belong to the signed-in organization and need an API key. Check the local
CLI with `keenable monitors --help`. Monitor commands are not pre-approved: each one asks
for a tool approval. Install, keys, exit codes and the query privacy rule are in the
keenable skill.

## Sign in

When a monitor command exits 3, find out where its key came from before you sign in. A
key in `--api-key` or `KEENABLE_API_KEY` wins over the stored login, so signing in does
not fix a rejected override. You know whether you passed `--api-key`. Check the
environment without printing the key:

```bash
if [ -n "$KEENABLE_API_KEY" ]; then echo "KEENABLE_API_KEY is set"; else echo "KEENABLE_API_KEY is not set"; fi
```

- `--api-key` was passed, or `KEENABLE_API_KEY` is set: that key was rejected. Ask the
  user to replace it, or to unset `KEENABLE_API_KEY` (or drop `--api-key`) and use the
  stored login, then retry.
- Neither: sign in with the two-step login, so the user sees the link while the
  command is not running. Plain `keenable login` blocks without a terminal.

```bash
keenable login --non-interactive
```

It prints one JSON line. Show the user `browser_url` and `verification_code`, then run
the `next_step` array as the command's arguments, unchanged. Never ask for the key in
chat.

## 1. Reuse an active monitor

Before you create one, read every page of the list. Compare only active monitors with
the request, on every setting that decides what the user gets: the topic
(`search.query`), `search.objective`, `search.exclude_domains`, `search.moderation`,
`min_importance`, `max_results`, the schedule and the delivery destination. Reuse one
only when all of them fit. When a monitor is close but differs, tell the user how, and
ask whether to use it as it is or to create a separate one; don't change it, since it
belongs to the whole organization.

```bash
keenable monitors list --status active --json
keenable monitors list --status active --cursor CURSOR --json
```

While the answer has a `next_cursor`, pass it as `--cursor`. Conclude there is no match
only after the last page. A matching paused monitor sends nothing: ask the user before
you resume it, since it belongs to the whole organization.

## 2. Create a monitor

Write the topic as a public search, not a copy of the user's words. Keenable stores it
as the monitor's query, which others in the organization can read. Keep internal host
names, private URLs, tokens, paths and personal data out of it, `--name` and
`--objective`. If leaving them out would change what the user wants watched, ask for a
safe wording first.

Pick one idempotency key for this request (for example a random UUID) and keep it. A
create that failed with exit 7 or 9 may still have created the monitor: retry with the
same key and the same arguments within 24 hours, and the API returns that monitor instead
of a second one. Without the key, list the monitors to check before you create again.

```bash
keenable monitors create "new model releases by xAI" --live --idempotency-key 3f2c9a1e-xai-releases
keenable monitors create "EU AI Act enforcement" --interval 1d --idempotency-key 8d41b7c0-ai-act
keenable monitors create "rate decisions" --cron "0 9 * * *" --timezone Europe/London --idempotency-key 51e0aa92-rates
```

`--live` delivers each result as it is found, `--interval 1d` makes a daily digest, and
`--cron` with `--timezone` delivers at a set time. With no schedule flag, a delivery
comes every ten minutes. Save the returned monitor `id`. A delivery with results costs
credits; tell the user before you create a monitor that delivers often.

## 3. Read deliveries

```bash
keenable monitors deliveries mon_123 --json
keenable monitors deliveries mon_123 --after dlv_42 --json
keenable monitors delivery-page mon_123 dlv_42 --cursor CURSOR --json
```

Deliveries come oldest first, 50 a page, and are kept for ten days. Process each one:

1. **Check `reason` first.** A delivery with no results and a `reason` did not run its
   search. For `insufficient_credits`, tell the user that the account is out of credits
   and nothing was delivered; for any other reason, report it. Only a delivery with no
   results and no `reason` means the search found nothing new.
2. **Read the whole delivery.** Show titles and links. While the delivery has a
   `next_cursor`, run `delivery-page` with it until there is none.
3. **Move the checkpoint.** After the delivery is fully processed, save its `id` as the
   last processed delivery.

When the list answer's top-level `has_more` is true, run `deliveries --after` with the
last processed id at once, and repeat until `has_more` is false. Do not wait for the
next scheduled read: the backlog expires after ten days. Keep the per-delivery
`next_cursor` loop separate from this one.

## 4. Future updates

A CLI command runs once. For updates later, use the host's scheduler to read deliveries
with `--after`, or a webhook URL the user supplied. Tell the user where updates arrive
and how often.

A webhook's signing secret (`webhook.secret`) is returned only once, by the `create` or
`update` that adds the webhook; a later `get` does not return it, and the receiver needs
it to check signatures. Don't add a webhook until the user has said where the secret
goes: a file only they can read, or a secret manager they load from it. Never run the
command so that its output reaches the session: send both stdout and stderr to that
file, which only the user opens. `--fields` and `--jq` do not hide the secret: they
print it on stderr too.

```bash
umask 077; keenable monitors create "OpenSSL CVEs" --webhook https://example.com/hook --idempotency-key c7b2e410-openssl > "$SECRET_FILE" 2>&1
```

`SECRET_FILE` is the path the user chose. Check the exit code, not the file. On exit 0,
tell the user the monitor was created and that the file holds its id and the secret; ask
them for the monitor id rather than reading the file. On any other exit, the file holds
the error: ask the user to share its `error`, `code` and `message`, never the whole file.

## 5. Test, pause and delete

```bash
keenable monitors trigger mon_123
keenable monitors pause mon_123
keenable monitors resume mon_123
```

`trigger` runs the monitor now; read its delivery with `deliveries --after`. Confirm the
monitor with the user before you delete it, and only then pass `--yes`. Keep keys and
webhook secrets out of chat.

A `not_found` error (exit 8) on a monitor id means the monitor is not there or is
already deleted; the same command fails again. Follow its `hint`: `keenable monitors
list` shows the monitors that exist, and `keenable monitors restore <ID>` brings back
one deleted in the last 30 days.
