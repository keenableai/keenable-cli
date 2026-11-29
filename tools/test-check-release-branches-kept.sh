#!/usr/bin/env bash
# Tests the static part of tools/check-release-branches-kept.sh: every
# spelling of a branch deletion fails it, look-alikes that delete nothing pass.
set -euo pipefail
cd "$(dirname "$0")/.."

tmp=$(mktemp -d)
trap 'chmod -R u+r "$tmp"; rm -rf "$tmp"' EXIT
failures=0

run() { CHECK_PATHS=$tmp tools/check-release-branches-kept.sh >/dev/null 2>&1; }

expect() { # expect pass|fail <line>
  printf '%s\n' "$2" >"$tmp/script.sh"
  if run; then got=pass; else got=fail; fi
  if [ "$got" != "$1" ]; then
    printf 'FAIL: expected %s, got %s: %s\n' "$1" "$got" "$2" >&2
    failures=$((failures + 1))
  fi
}

expect fail 'gh pr merge "$pr" --squash --delete-branch'
expect fail 'gh pr merge "$pr" --squash -d'
expect fail 'gh pr merge "$pr" -sd --match-head-commit "$head"'
expect fail 'git push origin --delete "$branch"'
expect fail 'git push -d origin "$branch"'
expect fail 'git push origin :release/v1.0.0'
expect fail 'git push origin ":$branch"'
expect fail "git push origin ':refs/heads/\$branch'"
expect fail 'gh api -X DELETE "repos/$repo/git/refs/heads/$branch"'
expect fail 'gh api --method DELETE "repos/$repo/git/refs/heads/$branch"'
expect fail 'curl --request "DELETE" "$api/git/refs/heads/$branch"'

expect pass 'gh pr merge "$pr" --repo "$repo" --squash --match-head-commit "$head"'
expect pass 'gh pr merge "$pr" --admin --squash'
expect pass 'git push origin HEAD:release/v1.0.0'
expect pass 'git push -u origin "$branch"'
expect pass 'gh api -X DELETE "repos/$repo/actions/caches/$id"'
expect pass 'gh pr merge "$pr" --repo "$tap" -d # release-branches-kept: other-branch'

# A file grep can't read fails the check instead of passing it unscanned.
if [ "$(id -u)" != 0 ]; then
  echo 'echo ok' >"$tmp/script.sh"
  chmod 000 "$tmp/script.sh"
  if run; then
    echo 'FAIL: an unreadable file passed the check' >&2
    failures=$((failures + 1))
  fi
  chmod 644 "$tmp/script.sh"
fi

# The repository itself passes.
if ! tools/check-release-branches-kept.sh >/dev/null; then
  echo 'FAIL: the repository fails the static check' >&2
  failures=$((failures + 1))
fi

if [ "$failures" -ne 0 ]; then
  echo "$failures check(s) failed" >&2
  exit 1
fi
echo "check-release-branches-kept: all checks passed"
