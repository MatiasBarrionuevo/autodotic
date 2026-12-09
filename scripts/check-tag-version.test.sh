#!/bin/sh
# Tests for check-tag-version.sh. Run: sh scripts/check-tag-version.test.sh
set -u
here=$(cd "$(dirname "$0")" && pwd)
script="$here/check-tag-version.sh"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
conf="$tmp/tauri.conf.json"
printf '{ "productName": "AuTo-DoTic", "version": "0.1.0" }\n' > "$conf"

fails=0
expect() { # expect <exit code> <tag> [text the output must contain]...
  want=$1; tag=$2; shift 2
  out=$(sh "$script" "$tag" "$conf" 2>&1); got=$?
  if [ "$got" -ne "$want" ]; then
    echo "FAIL $tag: exit $got, want $want ($out)"; fails=$((fails + 1)); return
  fi
  for text in "$@"; do
    case "$out" in *"$text"*) ;; *) echo "FAIL $tag: output lacks '$text' ($out)"; fails=$((fails + 1)) ;; esac
  done
  echo "ok   $tag"
}

expect 0 v0.1.0
expect 0 v0.1.0-rc.1
expect 1 v0.1.1 "does not match" "0.1.0"
expect 1 0.1.0
expect 1 v0.1.0.1

[ "$fails" -eq 0 ] || { echo "$fails failed"; exit 1; }
echo "all passed"
