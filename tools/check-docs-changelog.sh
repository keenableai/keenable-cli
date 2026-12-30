#!/usr/bin/env bash
# Stop a release whose version has no entry in the public docs changelog.
# 0.14.1, 0.15.0 and 0.15.1 all shipped before their entry was published.
# An entry is a bold heading that names the version: "**CLI 0.16.0: ...**".
# Run by cut-release.yml before it pushes the release branch.
# Usage: tools/check-docs-changelog.sh <version>
#   DOCS_CHANGELOG_URL  page to read (tests use a file:// URL)
set -euo pipefail

version=${1:?usage: tools/check-docs-changelog.sh <version>}
url=${DOCS_CHANGELOG_URL:-https://docs.keenable.ai/changelog.md}

# A prerelease is not announced in the docs.
if [[ "$version" == *-* ]]; then
  echo "$version is a prerelease: no docs changelog entry needed"
  exit 0
fi

# The docs CDN can hold an old copy for hours: a unique query string skips it.
case "$url" in
  http*) fetch_url="$url?release-check=$(date +%s)" ;;
  *) fetch_url=$url ;;
esac
# Fail closed: an unreadable page is not a published entry.
if ! page=$(curl -fsSL --retry 3 --max-time 30 "$fetch_url"); then
  echo "::error::could not read $url to check the CLI $version entry; re-run when it is up"
  exit 1
fi

if grep -qE "^[[:space:]]*\*\*CLI ${version//./\\.}([^0-9.]|\.[^0-9]|\.?$)" <<<"$page"; then
  echo "$url has a CLI $version entry"
  exit 0
fi
echo "::error::$url has no entry for CLI $version. Add one that starts with \"**CLI $version: ...**\" to changelog.mdx in keenable-external-docs, merge it, wait for the docs to deploy, then re-run."
exit 1
