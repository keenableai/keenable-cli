#!/usr/bin/env bash
# Tests for tools/release-checksums.sh: checksum files lose dist's trailing
# blank line, keep every hash, and still verify with sha256sum -c.
# Run: tools/test-release-checksums.sh
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"

printf 'archive one\n' >keenable-cli-x86_64-unknown-linux-musl.tar.gz
printf 'archive two\n' >keenable-cli-x86_64-pc-windows-msvc.zip
for f in keenable-cli-x86_64-unknown-linux-musl.tar.gz keenable-cli-x86_64-pc-windows-msvc.zip; do
  # As dist writes them: the sha256sum line, then a blank line.
  printf '%s\n\n' "$(sha256sum "$f")" >"$f.sha256"
done
printf '%s\n%s\n\n\n' "$(sha256sum keenable-cli-x86_64-unknown-linux-musl.tar.gz)" \
  "$(sha256sum keenable-cli-x86_64-pc-windows-msvc.zip)" >sha256.sum
cp keenable-cli-x86_64-unknown-linux-musl.tar.gz.sha256 before

bash "$here/release-checksums.sh" "$work"

fail() { echo "FAIL: $*" >&2; exit 1; }
for f in *.sha256 sha256.sum; do
  [ "$(tail -c 1 "$f" | od -An -c | tr -d ' ')" = '\n' ] || fail "$f does not end in a newline"
  [ "$(tail -c 2 "$f" | od -An -c | tr -d ' ')" != '\n\n' ] || fail "$f still ends in a blank line"
  grep -q '^$' "$f" && fail "$f has a blank line"
  sha256sum -c "$f" >/dev/null || fail "sha256sum -c $f"
done
[ "$(wc -l <sha256.sum)" -eq 2 ] || fail "sha256.sum lost a line"
# Only the trailing blank line went: the hash line is unchanged.
[ "$(head -n 1 before)" = "$(cat keenable-cli-x86_64-unknown-linux-musl.tar.gz.sha256)" ] ||
  fail "the hash line changed"
# Running it again changes nothing.
sum_before=$(cat ./*.sha256 sha256.sum | sha256sum)
bash "$here/release-checksums.sh" "$work"
[ "$(cat ./*.sha256 sha256.sum | sha256sum)" = "$sum_before" ] || fail "not idempotent"
# An empty checksum file is an error, never uploaded as is.
: >empty.sha256
if bash "$here/release-checksums.sh" "$work" 2>/dev/null; then fail "an empty file passed"; fi
# A missing directory, or one without the checksum files, is an error.
if bash "$here/release-checksums.sh" "$work/nope" 2>/dev/null; then fail "a missing directory passed"; fi
mkdir none
if bash "$here/release-checksums.sh" "$work/none" 2>/dev/null; then fail "an empty directory passed"; fi
mkdir only-sum && cp sha256.sum only-sum/
if bash "$here/release-checksums.sh" "$work/only-sum" 2>/dev/null; then fail "no *.sha256 passed"; fi
mkdir only-sha && cp keenable-cli-x86_64-pc-windows-msvc.zip.sha256 only-sha/
if bash "$here/release-checksums.sh" "$work/only-sha" 2>/dev/null; then fail "no sha256.sum passed"; fi
echo "release-checksums: all tests passed"
