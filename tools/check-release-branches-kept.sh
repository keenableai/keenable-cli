#!/usr/bin/env bash
# Fails if anything could delete a release/* branch.
#   tools/check-release-branches-kept.sh          # static: no tooling deletes branches
#   tools/check-release-branches-kept.sh --live   # also: GitHub blocks deleting release/*
# --live needs `gh` (GH_TOKEN in CI). An admin applies the ruleset once with:
#   gh api -X POST repos/keenableai/keenable-cli/rulesets --input .github/rulesets/keep-release-branches.json
# The live check sees which rules apply, not who may bypass them: reading a
# ruleset's bypass_actors needs admin rights, so keep that list empty by review.
# The one exception is the Homebrew tap's formula branch: tools/release-tap-pr.sh
# (and its test) may delete it on a line marked `release-branches-kept: other-branch`.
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

# One logical command per output line, as file:line:text: a line ending in a
# backslash is joined with the next as the shell does (backslash and newline
# removed, nothing added), so a command split across lines, even inside a
# word, is matched whole and reported at its first line.
logical_lines() {
  local list rc=0
  local -a files
  list=$(mktemp)
  if ! find "${paths[@]}" -type f ! -name check-release-branches-kept.sh \
    ! -name test-check-release-branches-kept.sh -print0 >"$list"; then
    rm -f "$list"
    return 2
  fi
  mapfile -d '' -t files <"$list"
  rm -f "$list"
  [ "${#files[@]}" -gt 0 ] || return 0
  awk '
    FNR == 1 && buf != "" { print prev ":" start ":" buf; buf = "" }
    {
      if (buf == "") start = FNR
      line = $0
      if (sub(/\\$/, "", line)) { buf = buf line; prev = FILENAME; next }
      print FILENAME ":" start ":" buf line
      buf = ""
    }
    END { if (buf != "") print prev ":" start ":" buf }
  ' "${files[@]}" || rc=$?
  return "$rc"
}

# The one allowed deletion: the Homebrew tap's formula branch, merged by
# tools/release-tap-pr.sh (and expected by its test). Only those two files may
# carry the marker, and only on a command aimed at the tap.
allowed() {
  case $1 in
    */tools/release-tap-pr.sh:* | tools/release-tap-pr.sh:* | */tools/test-release-tap-pr.sh:* | tools/test-release-tap-pr.sh:*) ;;
    *) return 1 ;;
  esac
  case $1 in *'release-branches-kept: other-branch'*) ;; *) return 1 ;; esac
  case $1 in *'--repo "$tap"'* | *'--repo keenableai/homebrew-tap'*) return 0 ;; esac
  return 1
}

scan_rc=0
lines=$(logical_lines) || scan_rc=$?
if [ "$scan_rc" != 0 ]; then
  err "could not scan ${paths[*]} (exit $scan_rc)"
else
  rc=0
  hits=$(printf '%s\n' "$lines" | grep -E -e "$pattern") || rc=$?
  case $rc in
    0)
      bad=""
      while IFS= read -r hit; do
        allowed "$hit" || bad+="$hit"$'\n'
      done <<<"$hits"
      [ -z "$bad" ] || err "tooling deletes branches; release branches must be kept:
${bad%$'\n'}" ;;
    1) ;;
    *) err "could not scan ${paths[*]} (grep exit $rc)" ;;
  esac
fi

if [ "${1:-}" = "--live" ]; then
  # Rules that apply to a release branch name, from every active ruleset (repo
  # and org); any deletion rule protects it. Check names across majors and a
  # prerelease, plus the branch this run is for when it is a release branch.
  refs=(release/v0.0.0 release/v1.0.0 release/v10.20.30-rc.1)
  for ref in "${GITHUB_HEAD_REF:-}" "${GITHUB_REF_NAME:-}"; do
    case $ref in release/*) refs+=("$ref") ;; esac
  done
  for ref in "${refs[@]}"; do
    # --paginate: the endpoint returns 30 rules a page, and the deletion rule
    # may be on any page; --jq then prints each page's rule types.
    rules=$(gh api --paginate "repos/$repo/rules/branches/$ref" --jq '.[].type' | paste -sd, -)
    case ",$rules," in
      *,deletion,*) ;;
      *) err "GitHub does not block deleting $ref in $repo (rules: ${rules:-none}). Ask an admin to run:
  gh api -X POST repos/$repo/rulesets --input .github/rulesets/keep-release-branches.json" ;;
    esac
  done
fi

[ "$fail" = 0 ] && echo "release branches are kept"
exit "$fail"
