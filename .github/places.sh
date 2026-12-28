#!/usr/bin/env bash
# Usage: places.sh <program>, on a Linux runner after servers.sh.
# Adds the test servers in the window and saves what it shows in target/smoke.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
program=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
out=$here/../target/smoke
mkdir -p "$out"
cd "$out"
rm -rf local places-data places-home
mkdir -p local places-home/Pictures places-home/.config places-data/config
# The tree of the local folder would push the servers off the screen.
printf '[browser]\ntree_follows = false\n' >places-data/config/settings.toml
cp "$here/../corpus/a.jpg" local/a.jpg
cp "$here"/../corpus/{a.jpg,b.jpg,c.png} places-home/Pictures/
mkdir -p places-home/Downloads local/pack/july
cp "$here"/../corpus/{a.jpg,b.jpg,c.png} local/pack/july
(cd local/pack && python3 -m zipfile -c ../../places-home/Pictures/trip.zip july)
rm -r local/pack
printf 'XDG_PICTURES_DIR="$HOME/Pictures"\nXDG_DOWNLOAD_DIR="$HOME/Downloads"\n' >places-home/.config/user-dirs.dirs
# The same server through a door, which is closed between two pictures of the script.
rm -f closed places-90-kept.png places-92-cached.png
python3 "$here/door.py" 3931 3923 closed &
door=$!
(
  until [ -e places-90-kept.png ]; do sleep 0.2; done
  touch closed
  until [ -e places-92-cached.png ]; do sleep 0.2; done
  rm closed
) &
keeper=$!
command -v xclip >/dev/null || sudo apt-get install -y xclip >/dev/null
rm -f places-110-copied.png
(
  until [ -e places-110-copied.png ]; do sleep 0.2; done
  timeout 5 xclip -o -selection clipboard -t text/uri-list >pasted.txt
) &
paster=$!
trap 'kill $door $keeper $paster 2>/dev/null || true' EXIT
# No key store runs here, so the passwords stay in the memory of the program.
# The user has rclone in the search path.
HOME=$PWD/places-home PATH=$(dirname "$FM_TEST_RCLONE"):$PATH XDG_CONFIG_HOME=$PWD/places-home/.config timeout 300 "$program" --script "$here/places.script" --data-dir places-data
if grep -rlF -e "$FM_TEST_COPYPARTY_PASSWORD" -e "$FM_TEST_SFTP_PASSWORD" -e "$FM_TEST_DAV_PASSWORD" -e "$FM_TEST_SMB_PASSWORD" -e "$FM_TEST_S3_PASSWORD" places-data; then
  echo "A password is in a file"
  exit 1
fi
# What a file manager would copy.
python3 - pasted.txt "$FM_TEST_SFTP_FOLDER" <<'PY'
import filecmp, os, sys, urllib.parse
lines = open(sys.argv[1]).read().split()
paths = [urllib.parse.unquote(line.removeprefix("file://")) for line in lines]
# Select all leaves hidden files out.
there = sorted(name for name in os.listdir(sys.argv[2]) if not name.startswith("."))
assert sorted(map(os.path.basename, paths)) == there, (paths, there)
for path in paths:
    there = os.path.join(sys.argv[2], os.path.basename(path))
    if os.path.isfile(there):
        assert filecmp.cmp(path, there, shallow=False), path
print(len(paths), "files of the SFTP server are on the clipboard")
PY
# The picture itself, since the name in the strip comes without it.
colors=$(convert places-69-opened.png -crop 400x300+400+266 +repage -format '%k' info:)
if [ "$colors" -lt 100 ]; then
  echo "The picture that was opened from the browser is not on screen"
  exit 1
fi
# What was asked about the file that was dropped there.
grep 'a\.jpg' "${FM_TEST_COPYPARTY_LOG%/*}/3925.log" | tail -20 || true
cmp local/a.jpg "$FM_TEST_DESK/a.jpg"
cmp local/a.jpg places-home/Downloads/a.jpg
cmp "$here/../corpus/b.jpg" places-home/Downloads/b.jpg
rm "$FM_TEST_DESK/a.jpg"
grep -q 'name = "nas"' places-data/config/connections.toml
grep -q 'host_key = "SHA256:' places-data/config/connections.toml
# A film: no picture beside it is read while it plays, and a later start goes on where it was left.
film() {
  FASTMEDIA_PASSWORD=$FM_TEST_COPYPARTY_PASSWORD timeout 120 "$program" \
    --script "$here/places-film-$1.script" --data-dir places-data copyparty://127.0.0.1:3923/photos/trip/1.mp4
}
lines=$(wc -l <"$FM_TEST_COPYPARTY_LOG")
film 1
# Small pictures for the strip are fine. They come from another request.
if tail -n "+$((lines + 1))" "$FM_TEST_COPYPARTY_LOG" | grep -E 'trip/[23]\.jpg' | grep -vE '[?&]th'; then
  echo "A picture was read while the film played"
  exit 1
fi
tail -n "+$((lines + 1))" "$FM_TEST_COPYPARTY_LOG" | grep -q 'trip/1\.mp4'
film 2
film 3
rm -rf places-data places-home
