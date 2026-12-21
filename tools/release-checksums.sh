#!/usr/bin/env bash
# Rewrite each release checksum file (*.sha256, sha256.sum) so it ends in
# exactly one newline. dist writes "<hash>  <file>\n\n": BusyBox
# `sha256sum -c` (Alpine) reads the blank line as a malformed entry and
# exits 1 (CLI-28). Only trailing blank lines change, never a hash.
# Run by release.yml's host job on the files it uploads.
# Usage: tools/release-checksums.sh <dir>
set -euo pipefail

dir=${1:?usage: tools/release-checksums.sh <dir>}
shopt -s nullglob
for file in "$dir"/*.sha256 "$dir"/sha256.sum; do
  [ -f "$file" ] || continue
  # $(...) drops every trailing newline; printf puts one back.
  body=$(cat "$file")
  if [ -z "$body" ]; then
    echo "error: $file is empty" >&2
    exit 1
  fi
  printf '%s\n' "$body" >"$file.tmp"
  mv "$file.tmp" "$file"
done
