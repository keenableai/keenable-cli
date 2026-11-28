#!/usr/bin/env bash
# Fails if anything could delete a release/* branch.
#   tools/check-release-branches-kept.sh          # static: no tooling deletes branches
#   tools/check-release-branches-kept.sh --live   # also: GitHub blocks deleting release/*
# --live needs `gh` (GH_TOKEN in CI). An admin applies the ruleset once with:
#   gh api -X POST repos/keenableai/keenable-cli/rulesets --input .github/rulesets/keep-release-branches.json
set -euo pipefail
cd "$(dirname "$0")/.."

repo=${GITHUB_REPOSITORY:-keenableai/keenable-cli}
fail=0
err() { printf 'error: %s\n' "$*" >&2; fail=1; }

# Merges delete their head branch with --delete-branch; pushes delete with
# --delete, -d or an empty source (":ref"); the API with DELETE on git/refs.
pattern='--delete-branch|git push[^#]*([[:space:]]--delete|[[:space:]]-d[[:space:]]|[[:space:]]:[A-Za-z0-9_./$])|-X[[:space:]]*DELETE[^#]*refs'
hits=$(grep -rnE --exclude=check-release-branches-kept.sh -e "$pattern" tools .github || true)
[ -z "$hits" ] || err "tooling deletes branches; release branches must be kept:
$hits"

if [ "${1:-}" = "--live" ]; then
  # Rules that apply to a release branch name, from every active ruleset
  # (repo and org). Any deletion rule protects it.
  rules=$(gh api "repos/$repo/rules/branches/release/v0.0.0" --jq '[.[].type] | join(",")')
  case ",$rules," in
    *,deletion,*) ;;
    *) err "GitHub does not block deleting release/* in $repo (rules: ${rules:-none}). Ask an admin to run:
  gh api -X POST repos/$repo/rulesets --input .github/rulesets/keep-release-branches.json" ;;
  esac
fi

[ "$fail" = 0 ] && echo "release branches are kept"
exit "$fail"
