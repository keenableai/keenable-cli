#!/usr/bin/env bash
# Fails if anything could delete a release/* branch.
#   tools/check-release-branches-kept.sh          # static: no tooling deletes branches
#   tools/check-release-branches-kept.sh --live   # also: GitHub blocks deleting release/*
# --live needs `gh` (GH_TOKEN in CI). An admin applies the ruleset once with:
#   gh api -X POST repos/keenableai/keenable-cli/rulesets --input .github/rulesets/keep-release-branches.json
# The live check sees which rules apply, not who may bypass them: reading a
# ruleset's bypass_actors needs admin rights, so keep that list empty by review.
# A line that deletes some other branch (not release/*) carries the marker
# `release-branches-kept: other-branch` in a comment, which the static check skips.
# CHECK_PATHS (default "tools .github") is what the static check scans;
# tools/test-check-release-branches-kept.sh points it at fixtures.
set -euo pipefail
cd "$(dirname "$0")/.."

repo=${GITHUB_REPOSITORY:-keenableai/keenable-cli}
fail=0
err() { printf 'error: %s\n' "$*" >&2; fail=1; }

# Ways to delete a branch: `gh pr merge --delete-branch` or `-d` (also in a
# bundle such as `-sd`); `git push --delete`, `-d`, or an empty source refspec
# (`:ref`, quoted or not); the API with DELETE on git/refs.
q="[\"']"
short_d='-[A-Za-z]*d[A-Za-z]*([[:space:]]|$)'
patterns=(
  '--delete-branch'
  "gh pr merge[^#]*[[:space:]]$short_d"
  "git push[^#]*[[:space:]](--delete([[:space:]]|$)|$short_d|$q?\\+?:[^[:space:]])"
  "(-X|--method|--request)[[:space:]=]*$q?DELETE[^#]*refs"
)
pattern=$(IFS='|'; echo "${patterns[*]}")

read -r -a paths <<<"${CHECK_PATHS:-tools .github}"
rc=0
hits=$(grep -rnE --exclude=check-release-branches-kept.sh --exclude=test-check-release-branches-kept.sh \
  -e "$pattern" "${paths[@]}") || rc=$?
if [ "$rc" = 0 ]; then
  hits=$(printf '%s\n' "$hits" | grep -v 'release-branches-kept: other-branch' || true)
  [ -n "$hits" ] || rc=1
fi
case $rc in
  0) err "tooling deletes branches; release branches must be kept:
$hits" ;;
  1) ;;
  *) err "could not scan ${paths[*]} (grep exit $rc)" ;;
esac

if [ "${1:-}" = "--live" ]; then
  # Rules that apply to a release branch name, from every active ruleset (repo
  # and org); any deletion rule protects it. Check names across majors and a
  # prerelease, plus the branch this run is for when it is a release branch.
  refs=(release/v0.0.0 release/v1.0.0 release/v10.20.30-rc.1)
  for ref in "${GITHUB_HEAD_REF:-}" "${GITHUB_REF_NAME:-}"; do
    case $ref in release/*) refs+=("$ref") ;; esac
  done
  for ref in "${refs[@]}"; do
    rules=$(gh api "repos/$repo/rules/branches/$ref" --jq '[.[].type] | join(",")')
    case ",$rules," in
      *,deletion,*) ;;
      *) err "GitHub does not block deleting $ref in $repo (rules: ${rules:-none}). Ask an admin to run:
  gh api -X POST repos/$repo/rulesets --input .github/rulesets/keep-release-branches.json" ;;
    esac
  done
fi

[ "$fail" = 0 ] && echo "release branches are kept"
exit "$fail"
