#!/usr/bin/env bash
# Tests for tools/release-npm-patch.sh: the hashes follow the patched package.
# Run: tools/test-release-npm-patch.sh (needs npm and network; the fixture is
# the unpatched @keenable/cli 0.15.0, as in tools/test-patch-npm-package.mjs)
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
fail() { echo "FAIL: $*" >&2; exit 1; }

npm pack --silent @keenable/cli@0.15.0 >/dev/null
mkdir distrib
tarball=keenable-cli-npm-package.tar.gz
mv keenable-cli-0.15.0.tgz "distrib/$tarball"
cp "distrib/$tarball" unpatched.tar.gz
old=$(sha256sum "distrib/$tarball" | cut -d' ' -f1)
echo "$old *$tarball" >distrib/sha256.sum
echo "{\"sha256\":\"$old\"}" >manifest.json

bash "$here/release-npm-patch.sh" distrib manifest.json
(cd distrib && sha256sum -c --quiet sha256.sum) || fail "sha256.sum has the old hash"
new=$(jq -r .sha256 manifest.json)
[ "$new" != "$old" ] && grep -q "$new" distrib/sha256.sum || fail "the manifest has the old hash"
tar -xOzf "distrib/$tarball" package/binary-install.js | grep -q 'Could not start' || fail "not patched"

bash "$here/release-npm-patch.sh" distrib manifest.json 2>/dev/null && fail "patched twice"

cp unpatched.tar.gz "distrib/$tarball"
echo "$old *$tarball" >distrib/sha256.sum
echo '{}' >manifest.json
bash "$here/release-npm-patch.sh" distrib manifest.json 2>/dev/null && fail "accepted a manifest without the package"
cmp -s unpatched.tar.gz "distrib/$tarball" || fail "patched a package the manifest does not list"
echo "release-npm-patch: all tests passed"
