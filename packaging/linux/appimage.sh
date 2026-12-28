#!/usr/bin/env bash
# Usage: appimage.sh <folder with the program and texts> <output.AppImage> <version>
set -euo pipefail

source_dir=$1
appimage=$2
version=$3
here=$(cd "$(dirname "$0")" && pwd)
id=io.github.udaysinh_git.FastMedia

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

fetch() {
  curl --fail --silent --show-error --location --retry 3 --output "$2" "$1"
  echo "$3  $2" | sha256sum --check --quiet
}
fetch https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage \
  "$work/appimagetool" ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0
# Without this file appimagetool downloads the newest runtime, unchecked.
fetch https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64 \
  "$work/runtime" 2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d
chmod +x "$work/appimagetool"

app="$work/AppDir"
install -Dm755 -t "$app/usr/bin" "$source_dir/fastmedia" "$source_dir/fm-worker"
install -Dm644 "$here/$id.desktop" "$app/usr/share/applications/$id.desktop"
install -Dm644 "$here/$id.svg" "$app/usr/share/icons/hicolor/scalable/apps/$id.svg"
install -Dm644 -t "$app/usr/share/licenses/fastmedia" "$source_dir"/LICENSE-*
ln -s "usr/share/applications/$id.desktop" "$app/$id.desktop"
ln -s "usr/share/icons/hicolor/scalable/apps/$id.svg" "$app/$id.svg"
ln -s usr/bin/fastmedia "$app/AppRun"

# Containers have no FUSE, so the tool unpacks itself instead of mounting.
ARCH=x86_64 VERSION=$version "$work/appimagetool" --appimage-extract-and-run \
  --no-appstream --runtime-file "$work/runtime" "$app" "$appimage"

cd "$work"
"$appimage" --appimage-extract >/dev/null
cmp squashfs-root/AppRun "$source_dir/fastmedia"
cmp squashfs-root/usr/bin/fm-worker "$source_dir/fm-worker"
