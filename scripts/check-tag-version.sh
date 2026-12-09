#!/bin/sh
# Usage: check-tag-version.sh <tag> [path to tauri.conf.json]
# Exits 0 when the tag is "v" + the app version, optionally with a
# "-suffix" (v0.1.0, v0.1.0-rc.1); otherwise prints why and exits 1.
set -eu
tag=${1:?usage: check-tag-version.sh <tag> [tauri.conf.json]}
conf=${2:-src-tauri/tauri.conf.json}
version=$(node -p 'require(process.argv[1]).version' "$(cd "$(dirname "$conf")" && pwd)/$(basename "$conf")")

case "$tag" in
  v*) base=${tag#v} ;;
  *) echo "tag $tag does not match tauri.conf.json version $version (tags start with v)"; exit 1 ;;
esac
base=${base%%-*}

if [ "$base" != "$version" ]; then
  echo "tag $tag does not match tauri.conf.json version $version"
  exit 1
fi
echo "tag $tag matches version $version"
