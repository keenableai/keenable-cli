---
name: keenable-monitors
description: Manages recurring web searches with the Keenable CLI and reads new deliveries. Use when someone wants to watch a topic over time, change a monitor or check what it found.
allowed-tools: Bash(keenable --version) Bash(keenable status)
---

# Watch a topic

Use the signed-in organization's Live Monitors. Check the local CLI with
`keenable monitors --help`. Use `keenable login` if sign-in is required.

1. List existing monitors with `keenable monitors list --json`. Reuse a matching monitor when its topic, schedule and delivery destination already match the request.
2. For a requested standing search, create it with the topic in the user's words. For example, `keenable monitors create "new model releases by xAI" --live` delivers as results arrive. Use `--interval 1d` for a daily digest or `--cron '0 9 * * *' --timezone Europe/London` for 9 am London time. The default is every ten minutes. Save the returned monitor ID. A non-empty delivery can consume credits.
3. Read `keenable monitors deliveries MONITOR_ID --json`. Show titles and links. If a delivery contains a `next_cursor`, run `keenable monitors delivery-page MONITOR_ID DELIVERY_ID --cursor CURSOR --json` until the cursor is empty. Save the last fully processed delivery ID and pass it as `--after DELIVERY_ID` on the next read. A delivery with no results is a completed, empty delivery.
4. When future messages are requested, use the host's scheduler or a webhook destination the user supplied. Report where updates will arrive and how often. A CLI command by itself runs once.
5. To test a monitor on request, use `keenable monitors trigger MONITOR_ID` and check its next delivery. Pause with `keenable monitors pause MONITOR_ID`, resume with `keenable monitors resume MONITOR_ID`. Confirm the target before deleting a monitor. Keep credentials and webhook signing secrets out of chat.
