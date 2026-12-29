#!/usr/bin/env bash
# Tests for tools/patch-homebrew-formula.mjs, on the formula and archives of
# the published 0.15.1 (the unpatched output of the dist version in
# dist-workspace.toml). Run: tools/test-patch-homebrew-formula.sh
# Needs network. With brew on Linux it also installs the patched formula from
# a throwaway tap, which is what a user gets.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
tap=keenable-test-$$/formula
brew=$(command -v brew || true)
[ -n "$brew" ] || { [ -x /home/linuxbrew/.linuxbrew/bin/brew ] && brew=/home/linuxbrew/.linuxbrew/bin/brew; } || true
tapped=
installed=
cleanup() {
  [ -z "$installed" ] || "$brew" uninstall --force "$tap/keenable-cli" >/dev/null 2>&1 || true
  [ -z "$tapped" ] || "$brew" untap "$tap" >/dev/null 2>&1 || true
  rm -rf "$work"
}
trap cleanup EXIT
cd "$work"
fail() { echo "FAIL: $*" >&2; exit 1; }

# The edits match the text this dist version generates: check them against a
# new release's formula before moving this line.
grep -q '^cargo-dist-version = "0.31.0"$' "$here/../dist-workspace.toml" ||
  fail "dist changed: point this test at a formula the new version generated"

release=https://github.com/keenableai/keenable-cli/releases/download/v0.15.1
for file in keenable-cli.rb keenable-cli-{x86_64,aarch64}-unknown-linux-musl.tar.gz sha256.sum; do
  curl --proto '=https' -sSLf --retry 3 -O "$release/$file"
done
cp keenable-cli.rb unpatched.rb

node "$here/patch-homebrew-formula.mjs" keenable-cli.rb .
grep -q 'linux-gnu\.tar\.gz' keenable-cli.rb && fail "still downloads a gnu archive"
for arch in x86_64 aarch64; do
  archive=keenable-cli-$arch-unknown-linux-musl.tar.gz
  sha=$(awk -v f="*$archive" '$2 == f { print $1 }' sha256.sum)
  [ -n "$sha" ] || fail "no published hash of $archive"
  # tools/release-tap-pr.sh needs the sha256 on the line after its url.
  grep -A1 "/$archive\"" keenable-cli.rb | grep -q "sha256 \"$sha\"" || fail "wrong hash for $archive"
done
[ "$(grep -c apple-darwin.tar.gz keenable-cli.rb)" = 2 ] || fail "the macOS downloads changed"

cp keenable-cli.rb patched.rb
node "$here/patch-homebrew-formula.mjs" keenable-cli.rb . 2>/dev/null && fail "patched twice"
cmp -s keenable-cli.rb patched.rb || fail "a refused run changed the formula"
if command -v ruby >/dev/null; then ruby -c keenable-cli.rb >/dev/null || fail "not valid Ruby"; fi

if [ -z "$brew" ] && [ -n "${CI:-}" ]; then fail "CI needs brew to test the install"; fi
if [ -z "$brew" ] || [ "$(uname -s)" != Linux ]; then
  echo "patch-homebrew-formula: tests passed (no brew on Linux here: install not tested)"
  exit 0
fi
export HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_ANALYTICS=1 HOMEBREW_NO_ENV_HINTS=1
"$brew" list --formula keenable-cli >/dev/null 2>&1 && fail "keenable-cli is already installed with brew: uninstall it to run this test"
"$brew" tap-new --no-git "$tap" >/dev/null
tapped=1
cp keenable-cli.rb "$("$brew" --repository "$tap")/Formula/"
installed=1
"$brew" install "$tap/keenable-cli"
prefix=$("$brew" --prefix)
"$prefix/bin/keenable" --version | grep -q '0\.15\.1' || fail "the installed binary does not run"
for file in share/man/man1/keenable.1 share/man/man1/keenable-search.1 \
  etc/bash_completion.d/keenable share/zsh/site-functions/_keenable \
  share/fish/vendor_completions.d/keenable.fish; do
  # brew may compress a man page.
  [ -s "$prefix/$file" ] || [ -s "$prefix/$file.gz" ] || fail "$file is not installed"
done
"$brew" test "$tap/keenable-cli"
echo "patch-homebrew-formula: all tests passed"
