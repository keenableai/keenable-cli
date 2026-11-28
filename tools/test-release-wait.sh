#!/usr/bin/env bash
# Tests for tools/release-wait.sh against a fake `gh` that plays back one
# `gh run list` answer per poll, and a fake opener that logs each call and
# stays running (like a browser some openers wait for). Needs bash and jq.
# Run: tools/test-release-wait.sh
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/bin"

cat >"$work/bin/gh" <<'FAKE'
#!/usr/bin/env bash
# Fake gh. run list: the next line of $FAKE_DIR/polls (the last one repeats).
# run view: the waiting jobs of the current poll, from $FAKE_DIR/jobs.
jqf=""
args=("$@")
for ((i = 0; i < ${#args[@]}; i++)); do
  [ "${args[i]}" = "--jq" ] && jqf=${args[i + 1]}
done
answer() { if [ -n "$jqf" ]; then jq -r "$jqf" <<<"$1"; else printf '%s\n' "$1"; fi; }
case "$1 $2" in
  "run list")
    n=$(($(cat "$FAKE_DIR/n" 2>/dev/null || echo 0) + 1))
    echo "$n" >"$FAKE_DIR/n"
    total=$(wc -l <"$FAKE_DIR/polls")
    [ "$n" -le "$total" ] || n=$total
    answer "$(sed -n "${n}p" "$FAKE_DIR/polls")" ;;
  "run view")
    n=$(cat "$FAKE_DIR/n")
    total=$(wc -l <"$FAKE_DIR/jobs")
    [ "$n" -le "$total" ] || n=$total
    answer "$(sed -n "${n}p" "$FAKE_DIR/jobs")" ;;
  *) echo "fake gh: unexpected call: $*" >&2; exit 99 ;;
esac
FAKE
chmod +x "$work/bin/gh"

cat >"$work/bin/opener" <<'OPEN'
#!/usr/bin/env bash
echo "$1" >>"$FAKE_DIR/opened"
sleep 5
OPEN
chmod +x "$work/bin/opener"

resolved=$(PATH="$work/bin:$PATH" command -v gh)
[ "$resolved" = "$work/bin/gh" ] || { echo "setup: gh resolves to $resolved, not the fake" >&2; exit 1; }

fails=0
fail() { echo "FAIL $1"; fails=$((fails + 1)); }

none='[]'
running='[{"databaseId":1,"status":"in_progress","conclusion":"","url":"https://x/runs/1"}]'
waiting='[{"databaseId":1,"status":"waiting","conclusion":"","url":"https://x/runs/1"}]'
done_ok='[{"databaseId":1,"status":"completed","conclusion":"success","url":"https://x/runs/1"}]'
done_bad='[{"databaseId":1,"status":"completed","conclusion":"failure","url":"https://x/runs/1"}]'
host='{"jobs":[{"name":"host","status":"waiting"}]}'
both='{"jobs":[{"name":"host","status":"waiting"},{"name":"publish-homebrew-formula","status":"waiting"}]}'
idle='{"jobs":[]}'

# scenario <name> <want exit> <want opens> <polls...> -- <jobs per poll...>
scenario() {
  local name=$1 want_code=$2 want_opens=$3
  shift 3
  local dir="$work/$name"
  mkdir -p "$dir"
  : >"$dir/polls"
  : >"$dir/jobs"
  while [ "$1" != "--" ]; do printf '%s\n' "$1" >>"$dir/polls"; shift; done
  shift
  for j in "$@"; do printf '%s\n' "$j" >>"$dir/jobs"; done
  : >"$dir/opened"
  local code=0 t0=$SECONDS
  if FAKE_DIR=$dir PATH="$work/bin:$PATH" RELEASE_OPENER="$work/bin/opener" RELEASE_NO_OPEN="${NO_OPEN:-}" \
    RELEASE_WAIT_PAUSE=0 RELEASE_WAIT_TRIES=20 RELEASE_WAIT_APPEAR_SECONDS=60 \
    bash "$here/release-wait.sh" 9.9.9 >"$dir/out" 2>&1; then code=0; else code=$?; fi
  local took=$((SECONDS - t0)) asks opens
  # Asks are counted from the script's own output; the opener runs in the
  # background (it sleeps 5 s, like a browser some openers wait for), so give
  # it a moment to log its call.
  asks=$(grep -c "your approval:" "$dir/out" || true)
  local want_launches=$want_opens
  [ -n "${NO_OPEN:-}" ] && want_launches=0
  for _ in $(seq 1 30); do
    opens=$(wc -l <"$dir/opened" | tr -d ' ')
    [ "$opens" -ge "$want_launches" ] && break
    sleep 0.1
  done
  # A blocking launch would make the run take the opener's 5 s.
  if [ "$code" = "$want_code" ] && [ "$asks" = "$want_opens" ] && [ "$opens" = "$want_launches" ] && [ "$took" -lt 4 ]; then
    echo "ok   $name"
  else
    fail "$name: exit $code (want $want_code), asked $asks (want $want_opens), opened $opens (want $want_launches), ${took} s"
    sed 's/^/     /' "$dir/out"
  fi
}

# Both jobs start waiting in different polls: still one ask for that wait.
scenario one_ask_while_jobs_join 0 1 "$none" "$running" "$waiting" "$waiting" "$waiting" "$done_ok" -- \
  "$idle" "$idle" "$host" "$both" "$both" "$idle"
# A new wait after the first one ended asks again.
scenario asks_again_after_a_new_wait 0 2 "$waiting" "$running" "$waiting" "$done_ok" -- \
  "$host" "$idle" "$both" "$idle"
scenario no_ask_without_a_wait 0 0 "$running" "$done_ok" -- "$idle" "$idle"
scenario fails_when_the_run_fails 1 0 "$running" "$done_bad" -- "$idle" "$idle"
NO_OPEN=1 scenario no_open_only_prints 0 1 "$waiting" "$done_ok" -- "$host" "$idle"
grep -q "your approval: publish v9.9.9 (host) -> https://x/runs/1" "$work/no_open_only_prints/out" ||
  fail "no_open_only_prints: no approval line"
# Job names are data: quotes and AppleScript in them stay text.
scenario odd_job_names_are_text 0 1 "$waiting" "$done_ok" -- \
  '{"jobs":[{"name":"x\" & (do shell script \"touch /tmp/kn-pwned\") & \"","status":"waiting"}]}' "$idle"
[ ! -e /tmp/kn-pwned ] || fail "odd_job_names_are_text: a job name ran code"

if [ "$fails" = 0 ]; then echo "all passed"; else echo "$fails failed"; exit 1; fi
