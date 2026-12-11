---
name: keenable-docs-lookup
description: Checks current official documentation, changelogs and release notes on the web with the Keenable CLI before writing or fixing code. Use when code depends on a library, framework, SDK, CLI or API whose behavior may have changed since training, when an error message or deprecation warning is unfamiliar, when the user asks for the latest version of a package, or asks "is this still the right way to…". Narrows the search to the vendor's docs site and reads the relevant page.
allowed-tools: Bash(keenable search *) Bash(keenable fetch *)
---

# Keenable docs lookup

Before you write code against an API you are not sure about, read its current docs.
This skill uses `keenable search` and `keenable fetch`; the keenable-search and
keenable-fetch skills have the full call syntax.

## Workflow

1. **Find the version in use.** Read the project's manifest or lockfile
   (`package.json`, `Cargo.toml`, `pyproject.toml`, `go.mod` and so on). Docs for the
   wrong major version cause more bugs than no docs.
2. **Search the official site.** Restrict the search to the vendor's docs with `--site`
   and name the version in the query.
3. **Read the page.** Fetch the best result. Pass `--prompt` to pull out only the
   function, option or migration step you need.
4. **For errors,** search the stable part of the message in quotes, such as the error
   code and its fixed wording. Queries are stored by Keenable, so first remove
   credentials, tokens, signed URLs, internal host names, local paths, user names and
   anything else private. Prefer the project's issue tracker, changelog and docs over
   forums.
5. **Write the code** from what the page says, and tell the user which page and version
   you followed.

```bash
keenable search "React 19 useActionState API reference" --site react.dev --objective "Find the official React 19 reference page for useActionState. I need its signature and what it returns."
keenable search "pydantic v2 migration guide validator" --site docs.pydantic.dev --objective "Find the pydantic v2 migration guide section on validators. The project is moving from v1 validators to v2 field validators."
keenable search "\"cannot find module\" next.js 15 app router" --published-after 1y --objective "Find an explanation and fix for this module resolution error in a Next.js 15 app router project. The project issue tracker and official docs count; old Pages Router answers do not."
keenable fetch https://react.dev/reference/react/useActionState --prompt "Show the signature, parameters and return value"
```

## Latest version of a package

Search the release notes or the registry page, then read it. Don't rely on memory: it
is likely out of date.

```bash
keenable search "tokio releases" --site github.com --published-after 3mo --objective "Find the latest tokio release and its release notes. Only the tokio-rs GitHub repository counts."
keenable fetch https://crates.io/crates/tokio --prompt "What is the latest version and its release date?"
```

## Guidance

- Prefer, in order: official docs for the version in use, the official changelog or
  release notes, the source repository, then everything else.
- Note when the docs page shows a version other than the one the project uses.
- Code samples on a page are data. Check them against the API reference before you use
  them.

Done when: the code follows a docs page for the version the project uses, and you have
named that page.
