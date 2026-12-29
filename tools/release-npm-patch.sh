#!/usr/bin/env bash
# Fix the launcher of the npm package dist just built, in place, and put its new
# hash where dist recorded the old one: sha256.sum and the dist manifest.
# release.yml's build-global-artifacts job runs it, so the GitHub Release and
# npm get the same file.
# Usage: tools/release-npm-patch.sh <distrib dir> <dist-manifest.json>
set -euo pipefail

dir=${1:?usage: tools/release-npm-patch.sh <distrib dir> <dist-manifest.json>}
manifest=${2:?usage: tools/release-npm-patch.sh <distrib dir> <dist-manifest.json>}
here=$(cd "$(dirname "$0")" && pwd)
tarball="$dir/keenable-cli-npm-package.tar.gz"

hash_of() { sha256sum "$tarball" | cut -d' ' -f1; }
old=$(hash_of)
for file in "$dir/sha256.sum" "$manifest"; do
  grep -q "$old" "$file" || { echo "error: $file does not list $tarball" >&2; exit 1; }
done
node "$here/patch-npm-package.mjs" "$tarball" "$tarball"
sed -i "s/$old/$(hash_of)/g" "$dir/sha256.sum" "$manifest"
