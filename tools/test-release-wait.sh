#!/usr/bin/env bash
# Tests for tools/release-wait.sh against a fake `gh` that plays back one
# `gh run list` answer per poll, a fake opener that logs each call and stays
# running (like a browser some openers wait for), and, for the macOS path,
# stub `uname`, `open` and `osascript`. Needs bash and jq.
# Run: tools/test-release-wait.sh
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/bin" "$work/mac"

cat >"$work/bin/gh" <<'FAKE'
#!/usr/bin/env bash
# Fake gh. run list: the next line of $FAKE_DIR/polls (the last one repeats).
# run view: the jobs line of the same poll from $FAKE_DIR/jobs ("fail" = error).
jqf=""
args=("$@")
for ((i = 0; i < ${#args[@]}; i++)); do
  [ "${args[i]}" = "--jq" ] && jqf=${args[i + 1]}
done
answer() { if [ -n "$jqf" ]; then jq -r "$jqf" <<<"$1"; else printf '%s\n' "$1"; fi; }
line() { # <file> <n>
  local total
  total=$(wc -l <"$1")
  sed -n "$(($2 <= total ? $2 : total))p" "$1"
}
case "$1 $2" in
  "run list")
    n=$(($(cat "$FAKE_DIR/n" 2>/dev/null || echo 0) + 1))
    echo "$n" >"$FAKE_DIR/n"
    answer "$(line "$FAKE_DIR/polls" "$n")" ;;
  "run view")
    jobs=$(line "$FAKE_DIR/jobs" "$(cat "$FAKE_DIR/n")")
    [ "$jobs" = fail ] && exit 1
    answer "$jobs" ;;
  *) echo "fake gh: unexpected call: $*" >&2; exit 99 ;;
esac
FAKE

cat >"$work/bin/opener" <<'OPEN'
#!/usr/bin/env bash
echo "$1" >>"$FAKE_DIR/opened"
sleep 5
OPEN

# macOS stubs: the script's Darwin branch runs, but nothing really opens.
printf '#!/usr/bin/env bash\necho Darwin\n' >"$work/mac/uname"
printf '#!/usr/bin/env bash\necho "$1" >>"$FAKE_DIR/opened"\n' >"$work/mac/open"
printf '#!/usr/bin/env bash\nprintf "%%s\\n" "$@" >>"$FAKE_DIR/osascript.args"\necho --- >>"$FAKE_DIR/osascript.args"\n' >"$work/mac/osascript"
chmod +x "$work/bin/"* "$work/mac/"*

resolved=$(PATH="$work/bin:$PATH" command -v gh)
[ "$resolved" = "$work/bin/gh" ] || { echo "setup: gh resolves to $resolved, not the fake" >&2; exit 1; }

fails=0
fail() { echo "FAIL $1"; fails=$((fails + 1)); }

running='[{"databaseId":1,"status":"in_progress","conclusion":"","url":"https://x/runs/1"}]'
waiting='[{"databaseId":1,"status":"waiting","conclusion":"","url":"https://x/runs/1"}]'
done_ok='[{"databaseId":1,"status":"completed","conclusion":"success","url":"https://x/runs/1"}]'
done_bad='[{"databaseId":1,"status":"completed","conclusion":"failure","url":"https://x/runs/1"}]'
host='{"jobs":[{"databaseId":11,"name":"host","status":"waiting"}]}'
brew='{"jobs":[{"databaseId":12,"name":"publish-homebrew-formula","status":"waiting"}]}'
both='{"jobs":[{"databaseId":11,"name":"host","status":"waiting"},{"databaseId":12,"name":"publish-homebrew-formula","status":"waiting"}]}'
idle='{"jobs":[]}'

# scenario <name> <want exit> <want asks> <polls...> -- <jobs per poll...>
# NO_OPEN=1 only prints; MAC=1 runs the macOS branch with the stubs.
scenario() {
  local name=$1 want_code=$2 want_asks=$3
  shift 3
  local dir="$work/$name"
  mkdir -p "$dir"
  : >"$dir/polls"
  : >"$dir/jobs"
  while [ "$1" != "--" ]; do printf '%s\n' "$1" >>"$dir/polls"; shift; done
  shift
  local j
  for j in "$@"; do printf '%s\n' "$j" >>"$dir/jobs"; done
  : >"$dir/opened"
  local path="$work/bin:$PATH" opener="$work/bin/opener"
  if [ -n "${MAC:-}" ]; then path="$work/mac:$path"; opener=""; fi
  local code=0 t0=$SECONDS
  if FAKE_DIR=$dir PATH="$path" RELEASE_OPENER="$opener" RELEASE_NO_OPEN="${NO_OPEN:-}" \
    RELEASE_WAIT_PAUSE=0 RELEASE_WAIT_TRIES=20 RELEASE_WAIT_APPEAR_SECONDS=60 RELEASE_WAIT_REMIND_SECONDS="${REMIND:-600}" \
    bash "$here/release-wait.sh" 9.9.9 >"$dir/out" 2>&1; then code=0; else code=$?; fi
  local took=$((SECONDS - t0)) asks opens
  # Asks are counted from the script's own output. The opener runs in the
  # background, so give it a moment to log its call.
  asks=$(grep -c "your approval:" "$dir/out" || true)
  local want_opens=$want_asks
  [ -n "${NO_OPEN:-}" ] && want_opens=0
  for _ in $(seq 1 30); do
    opens=$(wc -l <"$dir/opened" | tr -d ' ')
    [ "$opens" -ge "$want_opens" ] && break
    sleep 0.1
  done
  # A blocking launch would make the run take the opener's 5 s.
  if [ "$code" = "$want_code" ] && [ "$asks" = "$want_asks" ] && [ "$opens" = "$want_opens" ] && [ "$took" -lt 4 ]; then
    echo "ok   $name"
  else
    fail "$name: exit $code (want $want_code), asked $asks (want $want_asks), opened $opens (want $want_opens), ${took} s"
    sed 's/^/     /' "$dir/out"
  fi
}

# host waits, then the Homebrew job joins the same approval: one ask.
scenario one_ask_while_jobs_join 0 1 "$running" "$waiting" "$waiting" "$waiting" "$done_ok" -- \
  "$idle" "$host" "$both" "$both" "$idle"
# You approved host before the Homebrew job reached the gate: it asks again,
# even with no poll in between where nothing waited.
scenario asks_for_a_job_waiting_after_approval 0 2 "$waiting" "$waiting" "$done_ok" -- \
  "$host" "$brew" "$idle"
scenario asks_again_after_a_new_wait 0 2 "$waiting" "$running" "$waiting" "$done_ok" -- \
  "$host" "$idle" "$brew" "$idle"
scenario one_ask_for_a_long_wait 0 1 "$waiting" "$waiting" "$waiting" "$done_ok" -- \
  "$host" "$host" "$host" "$idle"
# Jobs unreadable: still ask, once for the run.
scenario asks_once_when_jobs_are_unreadable 0 1 "$waiting" "$waiting" "$done_ok" -- fail fail "$idle"
# A transient gh error in the middle of one wait never asks twice.
scenario one_ask_when_jobs_turn_unreadable 0 1 "$waiting" "$waiting" "$done_ok" -- "$host" fail "$idle"
# Unreadable, then readable: the jobs may be a new approval, so it asks
# again; a second tab beats a silent wait.
scenario asks_again_when_jobs_turn_readable 0 2 "$waiting" "$waiting" "$waiting" "$done_ok" -- fail "$host" "$host" "$idle"
# An ask made while unreadable, then you approve host and the Homebrew job
# waits (with or without an idle poll between): it is asked for.
scenario asks_for_the_next_job_after_an_unreadable_wait 0 2 "$waiting" "$running" "$waiting" "$done_ok" -- fail "$idle" "$brew" "$idle"
scenario asks_for_the_next_job_right_after_an_unreadable_wait 0 2 "$waiting" "$waiting" "$done_ok" -- fail "$brew" "$idle"
# Unreadable at the start of a new wait after an announced one: it asks.
scenario asks_when_a_later_wait_is_unreadable 0 2 "$waiting" "$running" "$waiting" "$done_ok" -- "$host" "$idle" fail "$idle"
scenario no_ask_without_a_wait 0 0 "$running" "$done_ok" -- "$idle" "$idle"
scenario fails_when_the_run_fails 1 0 "$running" "$done_bad" -- "$idle" "$idle"
# It stops because the run failed, at once, not after running out of polls.
grep -q "release.yml did not succeed for v9.9.9 (failure)" "$work/fails_when_the_run_fails/out" ||
  fail "fails_when_the_run_fails: did not stop on the failed run"
[ "$(cat "$work/fails_when_the_run_fails/n")" = 2 ] || fail "fails_when_the_run_fails: kept polling after the failure"
# The run says waiting before its jobs do (an empty, successful read): no ask
# until the jobs show, then exactly one.
scenario empty_job_read_waits_for_the_jobs 0 1 "$waiting" "$waiting" "$done_ok" -- "$idle" "$host" "$idle"
# Still waiting long after the ask (a missed or partial approval): remind.
REMIND=0 scenario reminds_while_still_waiting 0 3 "$waiting" "$waiting" "$waiting" "$done_ok" -- \
  "$host" "$host" "$host" "$idle"
NO_OPEN=1 scenario no_open_only_prints 0 1 "$waiting" "$done_ok" -- "$host" "$idle"
grep -q "your approval: publish v9.9.9 (host) -> https://x/runs/1" "$work/no_open_only_prints/out" ||
  fail "no_open_only_prints: no approval line"

# macOS: a job name with quotes and AppleScript in it reaches osascript as a
# separate argument; the script source passed with -e never changes.
odd='x" & (do shell script "touch /tmp/kn-pwned") & "'
MAC=1 scenario macos_notification_passes_text_as_data 0 1 "$waiting" "$done_ok" -- \
  "{\"jobs\":[{\"databaseId\":13,\"name\":$(jq -Rn --arg n "$odd" '$n'),\"status\":\"waiting\"}]}" "$idle"
expected=$(printf '%s\n' -e 'on run argv' -e 'display notification (item 1 of argv) with title (item 2 of argv)' -e 'end run' \
  "publish v9.9.9 ($odd)" "keenable-cli v9.9.9 waits for your approval" ---)
[ "$(cat "$work/macos_notification_passes_text_as_data/osascript.args")" = "$expected" ] ||
  fail "macos_notification_passes_text_as_data: osascript got: $(cat "$work/macos_notification_passes_text_as_data/osascript.args")"
grep -qx "https://x/runs/1" "$work/macos_notification_passes_text_as_data/opened" ||
  fail "macos_notification_passes_text_as_data: open was not called with the run page"

if [ "$fails" = 0 ]; then echo "all passed"; else echo "$fails failed"; exit 1; fi
