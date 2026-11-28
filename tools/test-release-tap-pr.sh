#!/usr/bin/env bash
# Tests for tools/release-tap-pr.sh against a fake `gh`: canned JSON per call,
# filtered with the script's own --jq expressions (so the real jq filters
# run), and a log of every call. Needs bash and jq. Run: tools/test-release-tap-pr.sh
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/bin"
sha=0123456789abcdef0123456789abcdef01234567

cat >"$work/bin/gh" <<'FAKE'
#!/usr/bin/env bash
# Fake gh: FAKE_DIR holds the canned answers, calls.log the calls.
echo "$*" >>"$FAKE_DIR/calls.log"
jqf=""
args=("$@")
for ((i = 0; i < ${#args[@]}; i++)); do
  [ "${args[i]}" = "--jq" ] && jqf=${args[i + 1]}
done
answer() { if [ -n "$jqf" ]; then jq -r "$jqf" <<<"$1"; else printf '%s\n' "$1"; fi; }
case "$1 $2" in
  "api repos/"*"/branches/"*) [ -f "$FAKE_DIR/branch_missing" ] && exit 1; answer '{}' ;;
  "api repos/"*"/compare/"*) [ -f "$FAKE_DIR/compare_fails" ] && exit 1; answer "$(cat "$FAKE_DIR/compare.json")" ;;
  "pr list") answer "$(cat "$FAKE_DIR/pr_list.json")" ;;
  "pr create") echo "https://github.com/keenableai/homebrew-tap/pull/42" ;;
  "pr view") answer "$(cat "$FAKE_DIR/pr_view.json")" ;;
  "pr merge") ;;
  *) echo "fake gh: unexpected call: $*" >&2; exit 99 ;;
esac
FAKE
chmod +x "$work/bin/gh"

# Never fall through to a real, logged-in gh: the scenarios must run the fake.
resolved=$(PATH="$work/bin:$PATH" command -v gh)
[ "$resolved" = "$work/bin/gh" ] || { echo "setup: gh resolves to $resolved, not the fake" >&2; exit 1; }

fails=0
fail() { echo "FAIL $1"; fails=$((fails + 1)); }

# scenario <name> <want: merge N | refuse> <pr_list json> <compare json> [flag files...]
scenario() {
  local name=$1 want=$2 list=$3 compare=$4
  shift 4
  local dir="$work/$name"
  mkdir -p "$dir"
  printf '%s\n' "$list" >"$dir/pr_list.json"
  printf '%s\n' "$compare" >"$dir/compare.json"
  printf '{"mergeStateStatus":"CLEAN","headRefOid":"%s"}\n' "$sha" >"$dir/pr_view.json"
  local f
  for f in "$@"; do touch "$dir/$f"; done
  : >"$dir/calls.log"
  local code=0
  if FAKE_DIR=$dir PATH="$work/bin:$PATH" RELEASE_TAP_PAUSE=0 RELEASE_TAP_TRIES=2 \
    bash "$here/release-tap-pr.sh" 9.9.9 >"$dir/out" 2>&1; then code=0; else code=$?; fi
  local ok=1
  if [ "$want" = refuse ]; then
    [ "$code" = 1 ] || ok=0
    ! grep -q "^pr merge" "$dir/calls.log" || ok=0
  else
    [ "$code" = 0 ] || ok=0
    grep -qx "pr merge $want --repo keenableai/homebrew-tap --squash --delete-branch --match-head-commit $sha" "$dir/calls.log" || ok=0
    [ "$(grep -c "^pr merge" "$dir/calls.log")" = 1 ] || ok=0
  fi
  if [ "$ok" = 1 ]; then
    echo "ok   $name"
  else
    fail "$name: exit $code, want $want"
    sed 's/^/     /' "$dir/out" "$dir/calls.log"
  fi
}

formula_only='{"files":[{"status":"modified","filename":"Formula/keenable-cli.rb"}]}'
own_pr='[{"number":7,"isCrossRepository":false}]'

scenario opens_and_merges 42 '[]' "$formula_only"
grep -q "^pr create" "$work/opens_and_merges/calls.log" || fail "opens_and_merges: no PR opened"
grep -q "^pr list .*--base main" "$work/opens_and_merges/calls.log" || fail "pr list without --base main"

scenario reuses_its_own_pr 7 "$own_pr" "$formula_only"
! grep -q "^pr create" "$work/reuses_its_own_pr/calls.log" || fail "reuses_its_own_pr: opened a duplicate PR"
# The files checked are those of the pinned head commit, and that commit is merged.
grep -qx "api repos/keenableai/homebrew-tap/compare/main...$sha --jq .*" "$work/reuses_its_own_pr/calls.log" ||
  fail "compare is not pinned to the head commit"

# A fork's PR with the same head name is not ours: open our own (#42).
scenario ignores_a_fork_pr 42 '[{"number":5,"isCrossRepository":true}]' "$formula_only"

scenario refuses_an_extra_file refuse "$own_pr" \
  '{"files":[{"status":"modified","filename":"Formula/keenable-cli.rb"},{"status":"added","filename":"x.sh"}]}'
scenario refuses_a_deleted_formula refuse "$own_pr" '{"files":[{"status":"removed","filename":"Formula/keenable-cli.rb"}]}'
scenario refuses_a_lookalike_name refuse "$own_pr" '{"files":[{"status":"modified","filename":"Formula/keenable-cliXrb"}]}'
# A trailing newline in the name must not pass for the formula.
scenario refuses_a_trailing_newline_name refuse "$own_pr" '{"files":[{"status":"modified","filename":"Formula/keenable-cli.rb\n"}]}'
scenario refuses_no_files refuse "$own_pr" '{"files":[]}'
scenario fails_closed_when_compare_fails refuse "$own_pr" "$formula_only" compare_fails
scenario stops_without_the_branch refuse "$own_pr" "$formula_only" branch_missing

if [ "$fails" = 0 ]; then echo "all passed"; else echo "$fails failed"; exit 1; fi
