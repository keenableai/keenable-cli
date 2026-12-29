#!/usr/bin/env bash
# Tests for tools/release-npm-publish.sh against a fake `gh` and `npm`.
# Run: tools/test-release-npm-publish.sh
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
mkdir bin package

cat >bin/gh <<'EOF'
#!/usr/bin/env bash
n=$(($(cat gh-calls 2>/dev/null || echo 0) + 1))
echo "$n" >gh-calls
[ "$n" -ge "${FAKE_RELEASE_AFTER:-1}" ] || exit 1
echo "$FAKE_RELEASE"
EOF
cat >bin/npm <<'EOF'
#!/usr/bin/env bash
case "$1" in
  view)
    if [ "${3:-}" = dist-tags.latest ]; then echo "${FAKE_LATEST-1.2.2}"; exit 0; fi
    case "$FAKE_VIEW" in
      published) echo "$2" ;;
      missing) echo "npm error code E404" >&2; exit 1 ;;
      *) echo "npm error code E500" >&2; exit 1 ;;
    esac ;;
  publish) shift; echo "$*" >published ;;
esac
EOF
chmod +x bin/gh bin/npm
export PATH="$work/bin:$PATH" RELEASE_NPM_PAUSE=0 RELEASE_NPM_TRIES=3

pack() { # <version>
  printf '{"name":"@keenable/cli","version":"%s","supportedPlatforms":{"a":{"artifactName":"a.tar.gz"},"b":{"artifactName":"b.zip"},"c":{"artifactName":"b.zip"}}}' "$1" >package/package.json
  tar czf pkg.tar.gz package
}
full='{"isDraft":false,"assets":[{"name":"a.tar.gz"},{"name":"b.zip"},{"name":"sha256.sum"}]}'
fail() { echo "FAIL: $*" >&2; cat out >&2; exit 1; }
run() { # <expected exit> <version>; the environment picks the scenario
  rm -f published gh-calls
  local code=0
  bash "$here/release-npm-publish.sh" "$2" pkg.tar.gz >out 2>&1 || code=$?
  [ "$code" = "$1" ] || fail "$scenario: exit $code, expected $1"
}
published_as() { [ "$(cat published 2>/dev/null)" = "./pkg.tar.gz --access public --tag $1" ] || fail "$scenario: not published as $1"; }
not_published() { [ ! -e published ] || fail "$scenario: published"; }

pack 1.2.3
scenario="stable release"
FAKE_VIEW=missing FAKE_RELEASE=$full run 0 1.2.3
published_as latest

scenario="waits for the GitHub Release"
FAKE_VIEW=missing FAKE_RELEASE=$full FAKE_RELEASE_AFTER=3 run 0 1.2.3
published_as latest

scenario="older release after a newer one"
FAKE_LATEST=1.10.0 FAKE_VIEW=missing FAKE_RELEASE=$full run 0 1.2.3
published_as old

scenario="already on npm"
FAKE_VIEW=published FAKE_RELEASE=$full run 0 1.2.3
not_published

scenario="npm unreachable"
FAKE_VIEW=error FAKE_RELEASE=$full run 1 1.2.3
not_published

scenario="release never appears"
FAKE_VIEW=missing FAKE_RELEASE=$full FAKE_RELEASE_AFTER=99 run 1 1.2.3
not_published

scenario="release lacks an archive"
FAKE_VIEW=missing FAKE_RELEASE='{"isDraft":false,"assets":[{"name":"a.tar.gz"}]}' run 1 1.2.3
not_published
grep -q 'b.zip' out || fail "$scenario: the missing archive is not named"

scenario="draft release"
FAKE_VIEW=missing FAKE_RELEASE=${full/false/true} run 1 1.2.3
not_published

scenario="tarball of another version"
FAKE_VIEW=missing FAKE_RELEASE=$full run 1 1.2.4
not_published

scenario="prerelease"
pack 1.2.3-rc.1
FAKE_VIEW=missing FAKE_RELEASE=$full run 0 1.2.3-rc.1
published_as next

echo "release-npm-publish: all tests passed"
