#!/usr/bin/env bash
# Usage: dmg.sh <folder with the program and texts> <output.dmg> <version> <minimum macOS>
set -euo pipefail

source_dir=$1
dmg=$2
version=$3
min_macos=$4
here=$(cd "$(dirname "$0")" && pwd)

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
root="$work/FastMedia"
app="$root/FastMedia.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"

sed -e "s/@VERSION@/$version/" -e "s/@MIN_MACOS@/$min_macos/" "$here/Info.plist" >"$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"
cp "$source_dir/fastmedia" "$source_dir/fm-worker" "$app/Contents/MacOS/"
cp "$source_dir"/LICENSE-* "$app/Contents/Resources/"

# Apple Silicon blocks programs without any signature. An ad hoc signature needs no account.
codesign --force --sign - "$app/Contents/MacOS/fm-worker"
codesign --force --sign - "$app"
codesign --verify --deep --strict --verbose=2 "$app"

ln -s /Applications "$root/Applications"
# hdiutil sometimes fails with "Resource busy" on CI runners.
for attempt in 1 2 3; do
  if hdiutil create -volname FastMedia -srcfolder "$root" -format UDZO -fs HFS+ -ov "$dmg"; then
    break
  fi
  if [ "$attempt" = 3 ]; then exit 1; fi
  sleep 5
done
hdiutil verify "$dmg"
