#!/usr/bin/env bash
# Wait for a release to be published: tools/release-wait.sh X.Y.Z
#
# Polls the release workflow's runs on the vX.Y.Z tag. While a run waits for
# the protected `release` environment it asks for your approval once (opens the
# run page, and on macOS shows a notification), and asks again only after that
# wait has ended. Exits 0 once a run succeeded. tools/release.sh runs it.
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

log() { printf '\033[1m==>\033[0m %s\n' "$*"; }
die() { printf '\033[31merror:\033[0m %s\n' "$*" >&2; exit 1; }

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

asked=""
seen=0
start=$SECONDS
for _ in $(seq 1 "$tries"); do
  runs=$(gh run list --repo "$repo" --workflow release.yml --branch "v$version" \
    --json databaseId,status,conclusion,url 2>/dev/null || echo '[]')
  if [ "$(jq '[.[] | select(.conclusion == "success")] | length' <<<"$runs")" != 0 ]; then
    log "released: https://github.com/$repo/releases/tag/v$version"
    exit 0
  fi
  if [ "$(jq 'length' <<<"$runs")" != 0 ]; then
    seen=1
    waiting=$(jq -r '[.[] | select(.status == "waiting")][0] // empty | "\(.databaseId) \(.url)"' <<<"$runs")
    if [ -n "$waiting" ]; then
      run_id=${waiting%% *}
      # Once per wait of a run, whatever jobs join it during that wait.
      if [ "$asked" != "$run_id" ]; then
        jobs=$(gh run view "$run_id" --repo "$repo" --json jobs \
          --jq '[.jobs[] | select(.status == "waiting") | .name] | join(" + ")' 2>/dev/null || true)
        ask_approval "${waiting#* }" "publish v$version${jobs:+ ($jobs)}"
        asked=$run_id
      fi
    else
      asked="" # the wait is over: ask again if a new one starts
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
