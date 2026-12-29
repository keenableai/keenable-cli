# Install and log in

Check whether the CLI is installed:

```bash
keenable --version
```

If the command is not found, ask the user before you install software. Then use one of
these methods:

```sh
# macOS and Linux (Homebrew)
brew install keenableai/tap/keenable-cli

# macOS and Linux (installer script)
sh -c 's=$(curl --proto "=https" --tlsv1.2 -LsSf https://github.com/keenableai/keenable-cli/releases/latest/download/keenable-cli-installer.sh) && printf %s "$s" | sh'
```

```powershell
# Windows (PowerShell)
irm https://github.com/keenableai/keenable-cli/releases/latest/download/keenable-cli-installer.ps1 | iex
```

## API key

Search and one-URL fetch work without a key, on a free tier with per-IP rate limits.
A key raises the limits and unlocks multi-URL fetch, `--schema`, `--links`, `--images`
and monitors.

- If `KEENABLE_API_KEY` is set, the CLI uses it. Nothing else is needed.
- To log in without blocking on a browser, use the two-step flow. Step 1 prints one line
  of JSON with `browser_url`, `verification_code` and `next_step`:

  ```bash
  keenable login --non-interactive
  ```

  Show the user `browser_url` and `verification_code`. Then run `next_step` as argv, not
  through a shell. It waits for the approval and saves the key.

Never ask the user to paste a key into the chat. Don't pass a key with `--api-key` on the
command line: it ends up in the process list and shell history.

## Check the setup

```bash
keenable status
keenable doctor
```

`status` shows the account, the masked key and the balance. `doctor` checks the version,
network, certificates, proxy, API key, daemon and MCP clients, and prints a fix for each
problem.

Behind a corporate proxy, set `HTTPS_PROXY`. If the proxy inspects TLS, set
`SSL_CERT_FILE` to the company CA bundle. `-v` on any command shows the proxy, the
trusted CAs and the full error chain.
