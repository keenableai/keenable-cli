#!/usr/bin/env bash
# Tests for tools/release-tap-pr.sh against a fake `gh`: canned JSON per call,
# filtered with the script's own --jq expressions (so the real jq filters
# run), and a log of every call. Needs bash and jq. Run: tools/test-release-tap-pr.sh
set -uo pipefail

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

fails=0
# scenario <name> <expected exit 0|1> <expect merge yes|no> <pr_list> <compare> [flag files...]
scenario() {
  local name=$1 want_code=$2 want_merge=$3 list=$4 compare=$5
  shift 5
  local dir="$work/$name"
  mkdir -p "$dir"
  echo "$list" >"$dir/pr_list.json"
  echo "$compare" >"$dir/compare.json"
  echo "{\"mergeStateStatus\":\"CLEAN\",\"headRefOid\":\"$sha\"}" >"$dir/pr_view.json"
  for f in "$@"; do touch "$dir/$f"; done
  : >"$dir/calls.log"
  FAKE_DIR=$dir PATH="$work/bin:$PATH" RELEASE_TAP_PAUSE=0 RELEASE_TAP_TRIES=2 \
    bash "$here/release-tap-pr.sh" 9.9.9 >"$dir/out" 2>&1
  local code=$?
  local merged=no
  grep -q "^pr merge 42 .*--match-head-commit $sha" "$dir/calls.log" && merged=yes
  grep -q "^pr merge 7 .*--match-head-commit $sha" "$dir/calls.log" && merged=yes
  if [ "$code" = "$want_code" ] && [ "$merged" = "$want_merge" ]; then
    echo "ok   $name"
  else
    echo "FAIL $name: exit $code (want $want_code), merged $merged (want $want_merge)"
    sed 's/^/     /' "$dir/out" "$dir/calls.log"
    fails=$((fails + 1))
  fi
}

formula_only='{"files":[{"status":"modified","filename":"Formula/keenable-cli.rb"}]}'
own_pr='[{"number":7,"isCrossRepository":false}]'

scenario opens_and_merges 0 yes '[]' "$formula_only"
scenario reuses_its_own_pr 0 yes "$own_pr" "$formula_only"
# A fork's PR with the same head name is not ours: open our own (#42).
scenario ignores_a_fork_pr 0 yes '[{"number":5,"isCrossRepository":true}]' "$formula_only"
grep -q "^pr create" "$work/ignores_a_fork_pr/calls.log" || { echo "FAIL ignores_a_fork_pr: no PR opened"; fails=$((fails + 1)); }
grep -q "^pr list .*--base main" "$work/opens_and_merges/calls.log" || { echo "FAIL pr list without --base main"; fails=$((fails + 1)); }
scenario refuses_an_extra_file 1 no "$own_pr" \
  '{"files":[{"status":"modified","filename":"Formula/keenable-cli.rb"},{"status":"added","filename":"x.sh"}]}'
scenario refuses_a_deleted_formula 1 no "$own_pr" '{"files":[{"status":"removed","filename":"Formula/keenable-cli.rb"}]}'
scenario refuses_a_lookalike_name 1 no "$own_pr" '{"files":[{"status":"modified","filename":"Formula/keenable-cliXrb"}]}'
scenario fails_closed_when_compare_fails 1 no "$own_pr" "$formula_only" compare_fails
scenario stops_without_the_branch 1 no "$own_pr" "$formula_only" branch_missing
# The files checked are those of the pinned head commit, and that commit is merged.
grep -q "^api repos/keenableai/homebrew-tap/compare/main...$sha" "$work/reuses_its_own_pr/calls.log" ||
  { echo "FAIL compare is not pinned to the head commit"; fails=$((fails + 1)); }

[ "$fails" = 0 ] && echo "all passed" || { echo "$fails failed"; exit 1; }
