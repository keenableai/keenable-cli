#!/usr/bin/env bash
# Rewrite each release checksum file (*.sha256, sha256.sum) so it ends in
# exactly one newline. dist writes "<hash>  <file>\n\n": BusyBox
# `sha256sum -c` (Alpine) reads the blank line as a malformed entry and
# exits 1 (CLI-28). Only trailing blank lines change, never a hash.
# Run by release.yml's host job on the files it uploads.
# Usage: tools/release-checksums.sh <dir>
set -euo pipefail

dir=${1:?usage: tools/release-checksums.sh <dir>}
# A wrong directory must fail the release, not pass with nothing rewritten.
if [ ! -d "$dir" ]; then
  echo "error: $dir is not a directory" >&2
  exit 1
fi
if [ ! -f "$dir/sha256.sum" ]; then
  echo "error: no sha256.sum in $dir" >&2
  exit 1
fi
shopt -s nullglob
sums=("$dir"/*.sha256)
if [ ${#sums[@]} -eq 0 ]; then
  echo "error: no *.sha256 files in $dir" >&2
  exit 1
fi
for file in "${sums[@]}" "$dir/sha256.sum"; do
  # $(...) drops every trailing newline; printf puts one back.
  body=$(cat "$file")
  if [ -z "$body" ]; then
    echo "error: $file is empty" >&2
    exit 1
  fi
  printf '%s\n' "$body" >"$file.tmp"
  mv "$file.tmp" "$file"
done
