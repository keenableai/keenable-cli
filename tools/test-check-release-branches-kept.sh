#!/usr/bin/env bash
# Tests the static part of tools/check-release-branches-kept.sh: every
# spelling of a branch deletion fails it, look-alikes that delete nothing pass.
set -euo pipefail
cd "$(dirname "$0")/.."

tmp=$(mktemp -d)
trap 'chmod -R u+r "$tmp"; rm -rf "$tmp"' EXIT
failures=0

run() { CHECK_PATHS=$tmp tools/check-release-branches-kept.sh >/dev/null 2>&1; }

expect() { # expect pass|fail <text> [file under $tmp, default script.sh]
  rm -rf "${tmp:?}"/*
  local file="$tmp/${3:-script.sh}"
  mkdir -p "$(dirname "$file")"
  printf '%s\n' "$2" >"$file"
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
expect fail 'git push origin \
  --delete "$branch"'
expect fail 'gh pr merge "$pr" --squash \
  -d'

expect fail 'git push origin --de\
lete "$branch"'
expect fail 'gh pr merge "$pr" --delete-bra\
nch'
# File names are taken as they are: spaces and glob characters included.
expect fail 'git push origin --delete "$branch"' 'with space.sh'
expect fail 'git push origin --delete "$branch"' '[ab]*.sh'

# The marker exempts only the tap's merge, and only in the tap script and its test.
tap_merge='gh pr merge "$pr" --repo "$tap" --squash --delete-branch # release-branches-kept: other-branch'
expect pass "$tap_merge" tools/release-tap-pr.sh
expect pass 'grep -qx "pr merge 1 --repo keenableai/homebrew-tap --squash --delete-branch" calls.log # release-branches-kept: other-branch' tools/test-release-tap-pr.sh
expect fail "$tap_merge" tools/release.sh
expect fail "$tap_merge" script.sh
expect fail 'gh pr merge "$pr" --repo "$repo" --squash --delete-branch # release-branches-kept: other-branch' tools/release-tap-pr.sh
expect fail 'gh pr merge "$pr" --repo "$tap" --squash --delete-branch' tools/release-tap-pr.sh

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

# --live reads every page of rules: a fake gh prints the deletion rule as if
# from a second page, after other rules.
bin="$tmp/bin"
live() { # live pass|fail <rule types printed by the fake gh>
  rm -rf "${tmp:?}"/*
  mkdir -p "$bin" "$tmp/scan"
  printf '#!/usr/bin/env bash\ncase " $* " in *" --paginate "*) printf "%%s\\n" %s ;; *) echo required_signatures ;; esac\n' "$2" >"$bin/gh"
  chmod +x "$bin/gh"
  if PATH="$bin:$PATH" CHECK_PATHS="$tmp/scan" tools/check-release-branches-kept.sh --live >/dev/null 2>&1; then got=pass; else got=fail; fi
  if [ "$got" != "$1" ]; then
    printf 'FAIL: --live expected %s, got %s for rules: %s\n' "$1" "$got" "$2" >&2
    failures=$((failures + 1))
  fi
}
live pass 'required_signatures non_fast_forward deletion'
live fail 'required_signatures non_fast_forward'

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
