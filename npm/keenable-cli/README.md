# keenable-cli

The [Keenable](https://keenable.ai) CLI: web search, page fetch and monitors for AI agents, from your terminal or over MCP.

This package installs [`@keenable/cli`](https://www.npmjs.com/package/@keenable/cli), the main package, and gives you the same `keenable` command. For a new install, use the main package:

```sh
npm install -g @keenable/cli
keenable search "rust async patterns"
```

Source and docs: [github.com/keenableai/keenable-cli](https://github.com/keenableai/keenable-cli)

## Updating

```sh
npm install -g keenable-cli@latest
```

Both packages provide the `keenable` command, so npm refuses to install one over the other. To switch to the main package, run `npm uninstall -g keenable-cli` first.
