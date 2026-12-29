#!/usr/bin/env bash
# Publish the npm package of a release: tools/release-npm-publish.sh X.Y.Z <tarball>
#
# The package (@keenable/cli, built by dist) holds no binary: it downloads the
# archive for the user's platform from GitHub Release vX.Y.Z. So this waits
# until that release is public with every archive the package names, then runs
# `npm publish`. A version already on npm is done, so "Re-run failed jobs" is
# safe. Prereleases go to the `next` dist-tag. An older release published after a
# newer one goes to `old`, so `latest` never moves back.
# release.yml's publish-npm job runs it, with npm Trusted Publishing (OIDC).
# Tested by tools/test-release-npm-publish.sh.
set -euo pipefail

version=${1:-}
tarball=${2:-}
{ [ -n "$version" ] && [ -n "$tarball" ]; } || {
  echo "usage: tools/release-npm-publish.sh X.Y.Z <tarball>" >&2
  exit 2
}
repo=${RELEASE_REPO:-keenableai/keenable-cli}
pause=${RELEASE_NPM_PAUSE:-10}
tries=${RELEASE_NPM_TRIES:-180}

die() { echo "error: $*" >&2; exit 1; }
[ -f "$tarball" ] || die "no package at $tarball"
# npm reads a bare `dir/x.tgz` as a GitHub repository.
case "$tarball" in /*) ;; *) tarball="./$tarball" ;; esac

manifest=$(tar -xOzf "$tarball" package/package.json)
name=$(jq -r .name <<<"$manifest")
packed=$(jq -r .version <<<"$manifest")
[ "$packed" = "$version" ] || die "$tarball is $name $packed, not $version"
archives=$(jq -c '[.supportedPlatforms[].artifactName] | unique' <<<"$manifest")
[ "$(jq length <<<"$archives")" != 0 ] || die "$tarball names no release archives"

# Only a 404 means "not published"; any other failure must stop the job.
if out=$(npm view "$name@$version" version 2>&1); then
  if [ -n "$out" ]; then
    echo "$name@$version is already on npm; nothing to publish."
    exit 0
  fi
elif ! grep -q E404 <<<"$out"; then
  die "could not ask npm for $name@$version: $out"
fi

missing=$archives
for ((i = 0; i < tries; i++)); do
  # The release may not exist yet: this job starts with the one that creates it.
  release=$(gh release view "v$version" --repo "$repo" --json isDraft,assets 2>/dev/null || echo '{"isDraft":true,"assets":[]}')
  missing=$(jq -c --argjson want "$archives" 'if .isDraft then $want else $want - [.assets[].name] end' <<<"$release")
  [ "$missing" = "[]" ] && break
  sleep "$pause"
done
[ "$missing" = "[]" ] || die "release v$version is not public or lacks $missing; nothing was published. Fix the release, then use Re-run failed jobs"

case "$version" in
  *-*) tag=next ;;
  *)
    tag=latest
    current=$(npm view "$name" dist-tags.latest) || die "could not ask npm for the latest $name"
    if [ -n "$current" ] && [ "$(printf '%s\n' "$current" "$version" | sort -V | tail -1)" != "$version" ]; then
      tag=old
    fi ;;
esac
echo "Publishing $name@$version with dist-tag $tag"
npm publish "$tarball" --access public --tag "$tag"
