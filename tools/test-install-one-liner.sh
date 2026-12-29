#!/usr/bin/env bash
# The documented install one-liner must fail when curl is missing or the
# download fails: a plain `curl … | sh` runs sh on nothing, which exits 0
# (CLI-13). Runs the line from README.md with fake curls; no network.
# Run: tools/test-install-one-liner.sh
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fail() { echo "FAIL: $*" >&2; exit 1; }

line=$(grep -E 'keenable-cli-installer\.sh' "$root/README.md")
[ "$(printf '%s\n' "$line" | wc -l)" -eq 1 ] || fail "README.md should have one installer line"
for file in skills/keenable/rules/install.md src/update.rs; do
  grep -qF "$line" "$root/$file" || fail "$file has another installer line than README.md"
done

shell=$(command -v sh)
run() { PATH="$work/$1" "$shell" -c "$line" >"$work/out" 2>"$work/err"; }

mkdir "$work/none" "$work/failing" "$work/working"
for dir in none failing working; do ln -s "$shell" "$work/$dir/sh"; done
run none && fail "exit 0 without curl"
grep -q curl "$work/err" || fail "the error doesn't name curl"

printf '#!%s\nexit 22\n' "$shell" >"$work/failing/curl"
printf '#!%s\necho "echo installed"\n' "$shell" >"$work/working/curl"
chmod +x "$work"/*/curl
run failing && fail "exit 0 when the download failed"
# A download that breaks off: none of it may run, wherever it was cut.
for part in 'echo partial; # Copyright' 'echo partial; read -r X <<EOF'; do
  printf '#!%s\nprintf "%%s" "%s"\nexit 18\n' "$shell" "$part" >"$work/failing/curl"
  run failing && fail "exit 0 when the download broke off after: $part"
  grep -q partial "$work/out" && fail "ran part of a download: $part"
done
run working || fail "a good download failed"
grep -qx installed "$work/out" || fail "the installer did not run"
# The line is pasted into whatever shell the user has. PATH is set inside the
# shell, after its startup files, which could put the real curl back on it.
in_shell() {
  local flags=() set_path='export PATH="$STUB_PATH"'
  case $1 in
    */zsh) flags=(-f) ;;
    */fish) flags=(--no-config) set_path='set -gx PATH "$STUB_PATH"' ;;
  esac
  env -i HOME="$work" STUB_PATH="$2" "$1" ${flags[@]+"${flags[@]}"} -c "$set_path; $line"
}
for user_shell in bash zsh fish; do
  if ! path=$(command -v "$user_shell"); then
    [ -z "${CI:-}" ] || fail "CI needs $user_shell"
    echo "no $user_shell here: not tested"
    continue
  fi
  in_shell "$path" "$work/working" | grep -qx installed || fail "$user_shell can't run the line"
  in_shell "$path" "$work/none" 2>/dev/null && fail "$user_shell: exit 0 without curl"
done
echo "install one-liner: all tests passed"
