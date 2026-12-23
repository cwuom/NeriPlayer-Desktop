#!/usr/bin/env bash
# 从 DMG 里取出 .app 并启动一次。用法：CI=true launch-dmg.sh <DMG>
set -euo pipefail

if (( $# != 1 )); then
  echo "usage: $0 <dmg>" >&2
  exit 2
fi
script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
work_dir="$(mktemp -d)"
cleanup() {
  hdiutil detach "$work_dir/mount" -quiet 2>/dev/null || true
  rm -rf "$work_dir/app"
  rmdir "$work_dir/mount" "$work_dir" 2>/dev/null || true
}
trap cleanup EXIT

mkdir "$work_dir/mount" "$work_dir/app"
hdiutil attach "$1" -mountpoint "$work_dir/mount" -nobrowse -readonly -quiet
apps=("$work_dir/mount"/*.app)
(( ${#apps[@]} == 1 ))
ditto "${apps[0]}" "$work_dir/app/NeriPlayer.app"
hdiutil detach "$work_dir/mount" -quiet

executable="$(plutil -extract CFBundleExecutable raw "$work_dir/app/NeriPlayer.app/Contents/Info.plist")"
node "$script_dir/launch-app.mjs" "$work_dir/app/NeriPlayer.app/Contents/MacOS/$executable"
