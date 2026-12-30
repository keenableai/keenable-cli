#!/usr/bin/env bash
# Tests for tools/check-docs-changelog.sh, against a local copy of the page.
# Run: tools/test-check-docs-changelog.sh
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cat >"$work/changelog.md" <<'EOF'
**CLI on npm.** Install the CLI. In releases after 0.17.0, a flag is gone.

  **CLI 0.15.10: indented (29 December).** Text.
**CLI 0.14.1: a typo is an error (21 December).** From CLI 0.16.0, more.
**CLI 0.13.0.** Text.
EOF

fail() { echo "FAIL: $*" >&2; exit 1; }
check() { DOCS_CHANGELOG_URL="file://$1" bash "$here/check-docs-changelog.sh" "$2" >"$work/out" 2>&1; }

for v in 0.15.10 0.14.1 0.13.0; do
  check "$work/changelog.md" "$v" || fail "$v has an entry but was refused"
done
# 0.15.1 is only a prefix of 0.15.10; 0.16.0 and 0.17.0 are only mentioned in
# text; the dots are not wildcards.
for v in 0.15.1 0.16.0 0.17.0 0.14.10 0.1.0 0.14; do
  if check "$work/changelog.md" "$v"; then fail "$v has no entry but passed"; fi
  grep -q "has no entry for CLI $v" "$work/out" || fail "$v: the error does not name the version"
done
printf '**CLI 0x14y1: text**\n' >"$work/dots.md"
if check "$work/dots.md" 0.14.1; then fail "a dot matched any character"; fi
printf '**CLI 0.16.0-beta.1: preview**\n**CLI 0.16.0+build: text**\n' >"$work/beta.md"
if check "$work/beta.md" 0.16.0; then fail "a prerelease entry passed for the stable release"; fi
# Code and comments are not entries, but real entries after them still count.
cat >"$work/hidden.md" <<'EOF'
  ````md
  ```
  **CLI 0.20.0: in a fence**
  ```
  <!-- not a comment, this is code
  ````
**CLI 0.20.1: after the fence**
~~~
**CLI 0.20.2: in a tilde fence**
~~~
<!--
**CLI 0.20.3: in an HTML comment**
--> text
{/* one line */}
{/*
**CLI 0.20.4: in an MDX comment**
*/}
Inline code: the CLI keeps `<!--` and `{/*` in snippets.
**CLI 0.20.5: after the comments**
**CLI 0.20.7—an em dash after the version**
```js
**CLI 0.20.6: in an unclosed fence**
EOF
for v in 0.20.1 0.20.5 0.20.7; do
  check "$work/hidden.md" "$v" || fail "$v has an entry but was refused"
done
for v in 0.20.0 0.20.2 0.20.3 0.20.4 0.20.6; do
  if check "$work/hidden.md" "$v"; then fail "$v is only in code or a comment but passed"; fi
done
check "$work/changelog.md" 0.16.0-beta.1 || fail "a prerelease needs no entry"
if check "$work/missing.md" 0.14.1; then fail "an unreadable page passed"; fi
grep -q "could not read" "$work/out" || fail "an unreadable page gives the wrong error"
echo "check-docs-changelog: all tests passed"
