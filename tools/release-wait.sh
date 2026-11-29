#!/usr/bin/env bash
# Wait for a release to be published: tools/release-wait.sh X.Y.Z
#
# Polls the release workflow's runs on the vX.Y.Z tag. When jobs wait for the
# protected `release` environment it asks for your approval (opens the run
# page, and on macOS shows a notification): once per approval, not per poll.
# It asks when none of the waiting jobs was announced before, so jobs joining
# an approval you were already asked for don't ask again, and a job that waits
# after you approved the others does. Exits 0 once a run succeeded.
# tools/release.sh runs it.
# Tested by tools/test-release-wait.sh.
#
# RELEASE_NO_OPEN=1 only prints the link. RELEASE_OPENER=<cmd> opens the link
# with <cmd> instead (tests).
set -euo pipefail

version=${1:-}
[ -n "$version" ] || { echo "usage: tools/release-wait.sh X.Y.Z" >&2; exit 2; }
repo=${RELEASE_REPO:-keenableai/keenable-cli}
pause=${RELEASE_WAIT_PAUSE:-10}
tries=${RELEASE_WAIT_TRIES:-360}
appear=${RELEASE_WAIT_APPEAR_SECONDS:-900}
remind=${RELEASE_WAIT_REMIND_SECONDS:-600}

log() { printf '\033[1m==>\033[0m %s\n' "$*"; }
die() { printf '\033[31merror:\033[0m %s\n' "$*" >&2; exit 1; }
command -v gh >/dev/null || die "gh is required (brew install gh)"
command -v jq >/dev/null || die "jq is required (brew install jq)"

# Best effort and never blocking: the release goes on whether or not a
# browser or a notification shows up.
ask_approval() { # <url> <what>
  log "your approval: $2 -> $1 (Review deployments, approve)"
  [ "${RELEASE_NO_OPEN:-}" = 1 ] && return 0
  if [ -n "${RELEASE_OPENER:-}" ]; then
    "$RELEASE_OPENER" "$1" </dev/null >/dev/null 2>&1 &
  elif [ "$(uname)" = Darwin ]; then
    open "$1" </dev/null >/dev/null 2>&1 || true
    # The text goes in as data (argv), never as AppleScript source.
    osascript -e 'on run argv' -e 'display notification (item 1 of argv) with title (item 2 of argv)' -e 'end run' \
      "$2" "keenable-cli v$version waits for your approval" </dev/null >/dev/null 2>&1 || true
  elif command -v xdg-open >/dev/null 2>&1; then
    # Detached: some openers only return when the browser exits.
    nohup xdg-open "$1" </dev/null >/dev/null 2>&1 &
  fi
}

announced=" " # ids of the waiting jobs already asked for, space-separated
in_wait=0 # 1 while a wait you were asked about goes on; 0 once nothing waits
last_ask=0 # $SECONDS of the last ask: still waiting $remind s later asks again
seen=0
start=$SECONDS
for _ in $(seq 1 "$tries"); do
  runs=$(gh run list --repo "$repo" --workflow release.yml --branch "v$version" \
    --json databaseId,status,conclusion,url 2>/dev/null || echo '[]')
  # Explicit true: a jq that fails must never read as "released".
  if [ "$(jq 'any(.[]; .conclusion == "success")' <<<"$runs")" = true ]; then
    log "released: https://github.com/$repo/releases/tag/v$version"
    exit 0
  fi
  if [ "$(jq 'length' <<<"$runs")" != 0 ]; then
    seen=1
    waiting=$(jq -r '[.[] | select(.status == "waiting")][0] // empty | "\(.databaseId) \(.url)"' <<<"$runs")
    if [ -n "$waiting" ]; then
      run_id=${waiting%% *}
      # "ID NAME" per waiting job. A failed read and an empty one differ: an
      # empty read (the jobs' status lags the run's) waits for the next poll.
      readable=1
      jobs=$(gh run view "$run_id" --repo "$repo" --json jobs \
        --jq '.jobs[] | select(.status == "waiting") | "\(.databaseId) \(.name)"' 2>/dev/null) || readable=0
      if [ "$readable" = 1 ] && [ -z "$jobs" ]; then
        :
      elif [ -n "$jobs" ]; then
        fresh=1
        names=""
        while IFS= read -r job; do
          id=${job%% *}
          names="${names:+$names + }${job#* }"
          case "$announced" in *" $id "*) fresh=0 ;; esac
        done <<<"$jobs"
        # After an ask made while the jobs were unreadable, the jobs seen now
        # may be that approval or a new one; ask again rather than risk a
        # silent wait (a second tab beats a release that stalls).
        # Still waiting long after the ask (a missed or partial approval):
        # remind rather than wait silently.
        if [ "$fresh" = 0 ] && [ $((SECONDS - last_ask)) -ge "$remind" ]; then fresh=1; fi
        if [ "$fresh" = 1 ]; then
          ask_approval "${waiting#* }" "publish v$version ($names)"
          last_ask=$SECONDS
        fi
        while IFS= read -r job; do announced="$announced${job%% *} "; done <<<"$jobs"
        in_wait=1
      elif [ "$in_wait" = 0 ] || [ $((SECONDS - last_ask)) -ge "$remind" ]; then
        # Jobs unreadable (e.g. a transient gh error) at the start of a wait:
        # ask without them. Mid-wait, the ask already happened.
        ask_approval "${waiting#* }" "publish v$version"
        last_ask=$SECONDS
        in_wait=1
      fi
    else
      in_wait=0 # nothing waits: the next wait is a new approval
    fi
    # Every run finished and none succeeded (failed, cancelled, timed out).
    if [ "$(jq '[.[] | select(.status != "completed")] | length' <<<"$runs")" = 0 ]; then
      die "release.yml did not succeed for v$version ($(jq -r '[.[].conclusion] | join(", ")' <<<"$runs")): https://github.com/$repo/actions/workflows/release.yml"
    fi
  elif [ "$seen" = 0 ] && [ $((SECONDS - start)) -gt "$appear" ]; then
    die "no release.yml run for v$version after $appear s; the tag job may have failed: https://github.com/$repo/actions/workflows/cut-release.yml"
  fi
  sleep "$pause"
done
die "v$version is not released after $((tries * pause)) s: https://github.com/$repo/actions"
