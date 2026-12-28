#!/usr/bin/env bash
# Usage: smoke.sh <program>
# Opens pictures of the corpus in a real window and checks the timing file of each start. Then a
# script goes through a folder and saves what the window shows in target/smoke.
set -euo pipefail

program=$1
corpus=$(dirname "$0")/../corpus
out=$(dirname "$0")/../target/smoke
mkdir -p "$out"

# limited <seconds> <command...>: macOS has no `timeout`.
limited() {
  local seconds=$1 code=0
  shift
  # The scripts begin with the usual look and volume, whatever the last one has left.
  rm -f data/config/state.toml data/config/progress.toml
  "$@" &
  local running=$!
  (
    sleep "$seconds"
    echo "no end after $seconds s: $*" >&2
    kill -9 "$running"
  ) &
  local guard=$!
  wait "$running" || code=$?
  kill "$guard" 2>/dev/null || true
  return "$code"
}
summary=${GITHUB_STEP_SUMMARY:-/dev/null}

{
  echo "| ${RUNNER_OS:-This system}, ms since start | file read | preview | fit | device | first present |"
  echo "| --- | --- | --- | --- | --- | --- |"
} | tee -a "$summary"
# The first start on a runner also loads the drivers from disk, so one file is opened again.
for picture in a.jpg b.jpg c.png a.jpg; do
  timing="$out/$picture.json"
  rm -f "$timing"
  limited 120 "$program" "$corpus/$picture" --exit-after-first-frame --timing-json "$timing"
  jq -e 'all(.file_read, .preview_ready, .fit_ready, .device_ready, .first_present, .sharp_present; . != null)' "$timing" >/dev/null || {
    echo "$picture: a mark is missing in $(cat "$timing")"
    exit 1
  }
  jq -r --arg picture "$picture" \
    '[$picture, .file_read, .preview_ready, .fit_ready, .device_ready, .first_present]
     | "| " + (map(tostring) | join(" | ")) + " |"' "$timing" | tr -d '\r' | tee -a "$summary"
done

if limited 120 "$program" "$corpus/missing.jpg" --exit-after-first-frame; then
  echo "A missing file was opened"
  exit 1
fi

# The window on the virtual screen has to look like the reference of the tests.
if [ "${RUNNER_OS:-}" = Linux ]; then
  "$program" "$corpus/a.jpg" &
  trap 'kill $!' EXIT
  sleep 5
  import -window root -crop 1200x800+0+0 +repage "$out/window.png"
  kill $!
  trap - EXIT
  reference=$(dirname "$0")/../crates/fm-shell/tests/reference/a-1200x800.png
  # JPEG decoders differ by a few steps, which is below the 3% allowed here.
  # The reference has no texts in its title strip.
  below=1200x768+0+32
  convert "$out/window.png" -crop "$below" +repage "$out/below.png"
  convert "$reference" -crop "$below" +repage "$out/reference.png"
  different=$(compare -metric AE -fuzz 3% "$out/below.png" "$out/reference.png" "$out/difference.png" 2>&1) || true
  echo "Pixels of the window that differ from the reference: $different"
  awk -v n="${different%% *}" 'BEGIN { exit !(n ~ /^[0-9]/ && n + 0 <= 960) }'
fi

program=$(cd "$(dirname "$program")" && pwd)/$(basename "$program")
script=$(cd "$(dirname "$0")" && pwd)/viewer.script
corpus=$(cd "$corpus" && pwd)
cd "$out"
rm -rf pictures broken many films data
# The runners ask for less motion, and some scripts look at pictures on their way.
mkdir -p data/config
printf '[appearance]\nmotion = "on"\n' >data/config/settings.toml
mkdir -p pictures broken
cp "$corpus/a.jpg" pictures/1.jpg
cp "$corpus/b.jpg" pictures/2.jpg
cp "$corpus/c.png" pictures/3.png
{
  printf 'P5\n3000 2000\n255\n'
  # Lines of 997 bytes against rows of 3000, so the picture has slanted stripes.
  awk 'BEGIN { for (i = 0; i < 996; i++) line = line sprintf("%c", 65 + i / 16); for (;;) print line }' |
    head -c 6000000
} >pictures/4.pgm || true
head -c "$(($(wc -c <"$corpus/a.jpg") / 2))" "$corpus/a.jpg" >pictures/5.jpg
printf '\377\330\377\340 no picture follows' >broken/notes.jpg
printf '8BPS\0\001 no decoder reads this' >broken/poster.psd
limited 300 "$program" --script "$script" --data-dir data pictures/1.jpg
echo "The script went through the viewer"

rm -rf edits
mkdir -p edits
cp "$corpus/a.jpg" edits/1.jpg
limited 300 "$program" --script "$(dirname "$script")/edit.script" --data-dir data edits/1.jpg
cmp "$corpus/a.jpg" edits/1.jpg.bak
[ "$(ls -A edits | wc -l)" -eq 2 ] || {
  ls -lA edits
  echo "A save has left a file behind"
  exit 1
}
echo "The script turned, cut and saved a picture"
limited 300 "$program" --script "$(dirname "$script")/morph.script" --data-dir data pictures
echo "The script flew between the grid and the viewer"

mkdir -p many/album
for number in $(seq -w 1 60); do
  case $((10#$number % 3)) in
    0) cp "$corpus/a.jpg" "many/picture $number.jpg" ;;
    1) cp "$corpus/b.jpg" "many/picture $number.jpg" ;;
    2) cp "$corpus/c.png" "many/picture $number.png" ;;
  esac
done
limited 300 "$program" --script "$(dirname "$script")/browser.script" --data-dir data many
echo "The script went through the browser"

rm -rf looks
mkdir -p looks/album
for number in 1 2 4 6 7 8; do cp "$corpus/a.jpg" "looks/$number.jpg"; done
cp "$corpus/../crates/fm-video/tests/long.mp4" looks/3.mp4
cp "$corpus/c.png" looks/5.png
limited 300 "$program" --script "$(dirname "$script")/look.script" --data-dir data looks
[ "$(ls looks | wc -l)" -eq 9 ]
echo "The script looked at files from the grid and opened five together"

rm -rf mixed
mkdir -p mixed
cp "$corpus/a.jpg" mixed/picture.jpg
cp "$corpus/../crates/fm-video/tests/clip.mp4" mixed/film.mp4
cp "$corpus/../crates/fm-video/tests/song.mp3" mixed/song.mp3
cp "$corpus/models/spheres.glb" mixed/model.glb
mkdir -p mixed/album mixed/empty mixed/holiday
cp "$corpus/a.jpg" mixed/album/1.jpg
cp "$corpus/c.png" mixed/album/Cover.png
cp "$corpus/a.jpg" mixed/holiday/1.jpg
cp "$corpus/c.png" mixed/holiday/2.png
cp "$corpus/../crates/fm-video/tests/clip.mp4" mixed/holiday/3.mp4
limited 300 "$program" --script "$(dirname "$script")/thumbs.script" --data-dir data mixed
echo "The script saw a folder with files of every kind"
limited 300 "$program" --script "$(dirname "$script")/filter.script" --data-dir data mixed
echo "The script narrowed a folder down"

rm -rf desk
mkdir -p desk/to
cp "$corpus/a.jpg" desk/a.jpg
cp "$corpus/c.png" desk/b.png
cp "$corpus/b.jpg" desk/to/a.jpg
# The script stops this copy after the picture of its progress. Some runners copy 3 GB before that
# picture is saved, so there are 12. The file is sparse and takes no room itself.
: >desk/large.bin
if [ "${RUNNER_OS:-}" = Windows ]; then
  fsutil sparse setflag "$(cygpath -w "$PWD/desk/large.bin")"
fi
dd if=/dev/zero of=desk/large.bin bs=1 count=0 seek=12884901888 2>/dev/null
limited 300 "$program" --script "$(dirname "$script")/transfer.script" --data-dir data desk
rm desk/large.bin
if [ "$(uname -s)" = Darwin ]; then
  # A copy on the same drive shares the contents and is there before it can be stopped.
  rm -f desk/to/large.bin
fi
cmp "$corpus/a.jpg" desk/a.jpg
cmp "$corpus/b.jpg" desk/to/a.jpg
cmp "$corpus/c.png" desk/to/b.png
if [ "$(ls -A desk/to | wc -l)" -ne 2 ] || [ -e desk/b.png ]; then
  ls -AR desk
  exit 1
fi
echo "The script copied and moved files"
limited 300 bash "$(dirname "$script")/clipboard.sh" "$program" "$(dirname "$script")"

# A data folder of its own, so that the other scripts keep the defaults.
rm -rf settings-data
limited 300 "$program" --script "$(dirname "$script")/settings.script" --data-dir settings-data pictures
grep -qx 'names = false' settings-data/config/settings.toml
grep -qx 'wrap_at_end = false' settings-data/config/settings.toml
if grep -q 'ratings' settings-data/config/settings.toml; then
  echo "A setting that was reset is still in the file"
  exit 1
fi
echo "The script changed settings on their page"
rm -rf palette-data
limited 300 "$program" --script "$(dirname "$script")/palette.script" --data-dir palette-data pictures
grep -q 'browse.sort size' palette-data/config/state.toml
echo "The script ran commands from the palette"
rm -rf keys-data
limited 300 "$program" --script "$(dirname "$script")/keys.script" --data-dir keys-data pictures/1.jpg
limited 300 "$program" --script "$(dirname "$script")/keys-again.script" --data-dir keys-data pictures/1.jpg
grep -q 'F9.*view.info' keys-data/config/keys.toml
echo "The script changed keys, also for the next start"
rm -rf start-data
mkdir -p start-data/config
start=$PWD/pictures
if command -v cygpath >/dev/null; then
  start=$(cygpath -m "$start")
fi
printf '[browser]\nstart = "%s"\nthumbs_pictures = false\n[viewer]\nzoom_step = 100\nstatus = "full"\n[playback]\nstart_volume = 50\nvolume_step = 7\nautoplay = false\n' "$start" >start-data/config/settings.toml
limited 300 "$program" --script "$(dirname "$script")/start.script" --data-dir start-data
echo "The script began in the folder of the settings"

mkdir -p films
cp "$corpus/a.jpg" films/1.jpg
cp "$corpus/../crates/fm-video/tests/clip.mp4" films/2.mp4
cp "$corpus/c.png" films/3.png
limited 300 "$program" --script "$(dirname "$script")/video.script" --data-dir data films/1.jpg
echo "The script went through a video"
# A folder of its own, since the scripts count the files of films.
rm -rf player
mkdir -p player
cp "$corpus/../crates/fm-video/tests/clip.mp4" player/1.mp4
cp "$corpus/../crates/fm-video/tests/song.mp3" player/2.mp3
limited 300 "$program" --script "$(dirname "$script")/player.script" --data-dir data player/1.mp4
echo "The script used the controller"
limited 300 "$program" --script "$(dirname "$script")/start-film.script" --data-dir start-data player/1.mp4
echo "The script saw a film with other settings"
rm -rf subtitles loose
mkdir -p subtitles loose
cp "$corpus/../crates/fm-video/tests/clip.mp4" subtitles/1.mp4
subtitle() { printf '1\n00:00:00,000 --> 00:00:30,000\n%s\n' "$2" >"$1"; }
subtitle subtitles/1.srt "Beside the film"
subtitle loose/other.srt "Loaded by a command"
subtitle loose/dropped.srt "Dropped on the film"
limited 300 "$program" --script "$(dirname "$script")/subtitles.script" --data-dir data subtitles/1.mp4
grep -q "scale = 1.5" data/config/settings.toml
echo "The script saw subtitles"
rm -rf shapes frames shapes-data
mkdir -p shapes shapes-data/config
cp "$corpus/../crates/fm-video/tests/bars.mp4" shapes/1.mp4
cp "$corpus/../crates/fm-video/tests/upright.mp4" shapes/2.mp4
subtitle shapes/2.srt "Upright like the film"
frames=$PWD/frames
if command -v cygpath >/dev/null; then
  frames=$(cygpath -m "$frames")
fi
printf '[playback]\nframe_folder = "%s"\nresume = false\n' "$frames" >shapes-data/config/settings.toml
limited 300 "$program" --script "$(dirname "$script")/film-picture.script" --data-dir shapes-data shapes/1.mp4
# The third and the fourth number of a PNG are its sides.
sides() { od -An -tu1 -j16 -N8 "$1" | awk 'NF == 8 { print $3 * 256 + $4 "x" $7 * 256 + $8 }'; }
[ "$(sides frames/1\ *.png)" = 1920x1080 ]
[ "$(sides frames/2\ *.png)" = 360x640 ]
grep -q 'turn = 8' shapes-data/config/progress.toml
echo "The script cut, turned and saved the picture of a film"
rm -rf kept remembered
mkdir -p kept
cp "$corpus/../crates/fm-video/tests/long.mp4" kept/1.mp4
cp "$corpus/../crates/fm-video/tests/long.mp3" kept/2.mp3
limited 300 "$program" --script "$(dirname "$script")/remember-1.script" --data-dir remembered kept/1.mp4
limited 300 "$program" --script "$(dirname "$script")/remember-2.script" --data-dir remembered kept/1.mp4
if grep -q kept remembered/config/progress.toml; then
  echo "A path is in progress.toml"
  exit 1
fi
echo "The script found a film where it was left"
grep -A9 "^\[viewer\]" remembered/config/state.toml | grep -q "^width"
limited 300 "$program" --script "$(dirname "$script")/morph-film.script" --data-dir data films
echo "The script flew a video between the grid and the viewer"

rm -rf panels
mkdir -p panels
cp "$corpus/../crates/fm-meta/tests/photo.jpg" panels/01.jpg
cp "$corpus/b.jpg" panels/02.jpg
cp "$corpus/c.png" panels/03.png
cp "$corpus/icc.jpg" panels/04.jpg
for number in $(seq -w 5 18); do
  cp "$corpus/$([ $((10#$number % 3)) = 0 ] && echo b || echo a).jpg" "panels/$number.jpg"
done
cp "$corpus/models/spheres.glb" panels/19.glb
cp "$corpus/../crates/fm-video/tests/clip.mp4" panels/20.mp4
limited 300 "$program" --script "$(dirname "$script")/panels.script" --data-dir data panels/01.jpg
echo "The script used the panels at the edges"

rm -rf slides shows
mkdir -p slides shows/config
cp "$corpus/a.jpg" slides/1.jpg
cp "$corpus/b.jpg" slides/2.jpg
cp "$corpus/../crates/fm-video/tests/clip.mp4" slides/3.mp4
cp "$corpus/c.png" slides/4.png
printf '[slideshow]\nseconds = 1\nloop = false\nfade_ms = 200\n' >shows/config/settings.toml
limited 300 "$program" --script "$(dirname "$script")/slideshow.script" --data-dir shows slides/1.jpg
echo "The script watched a slideshow"

rm -rf songs
mkdir -p songs
for number in 1 2 3; do
  cp "$corpus/../crates/fm-video/tests/song.mp3" "songs/$number.mp3"
done
cp "$corpus/a.jpg" songs/4.jpg
limited 300 "$program" --script "$(dirname "$script")/queue.script" --data-dir data songs/1.mp3
echo "The script heard three songs"

rm -rf acts acts-song kept-files acts-data
mkdir -p acts acts-song kept-files acts-data/config
cp "$corpus/a.jpg" acts/1.jpg
cp "$corpus/../crates/fm-video/tests/long.mp4" acts/2.mp4
cp "$corpus/../crates/fm-video/tests/long.mp3" acts/3.mp3
cp "$corpus/c.png" acts/4.png
cp "$corpus/b.jpg" acts/5.jpg
cp "$corpus/../crates/fm-video/tests/song.mp3" acts-song/1.mp3
kept_files=$PWD/kept-files
if command -v cygpath >/dev/null; then
  kept_files=$(cygpath -m "$kept_files")
fi
printf '[files]\ntargets = ["%s"]\n' "$kept_files" >acts-data/config/settings.toml
limited 300 "$program" --script "$(dirname "$script")/file-actions.script" --data-dir acts-data acts/1.jpg
cmp "$corpus/a.jpg" acts/1.jpg
cmp "$corpus/../crates/fm-video/tests/long.mp4" acts/2.mp4
cmp "$corpus/../crates/fm-video/tests/long.mp4" kept-files/2.mp4
cmp "$corpus/../crates/fm-video/tests/long.mp3" kept-files/3.mp3
if [ "$(ls acts acts-song kept-files | tr '\n' ' ')" != "acts: 1.jpg 2.mp4 4.png 5.jpg  acts-song:  kept-files: 2.mp4 3.mp3 4.png " ]; then
  ls -AR acts acts-song kept-files
  exit 1
fi
echo "The script moved files from the viewer and took it back"

rm -rf models
mkdir -p models
cp "$corpus/models/"*.{glb,stl,ply,obj,mtl} models
cp "$corpus/a.jpg" models/a.jpg
cp "$corpus/c.png" models/z.png
printf 'glTF\002\000\000\000 cut off' >models/broken.glb
limited 300 "$program" --script "$(dirname "$script")/model.script" --data-dir data models/a.jpg
echo "The script looked at 3D models"
rm -rf measure shots measure-data
mkdir -p measure measure-data/config
cp "$corpus/measure/cube.stl" measure
shots=$PWD/shots
if command -v cygpath >/dev/null; then
  shots=$(cygpath -m "$shots")
fi
printf '[playback]\nframe_folder = "%s"\n[model]\nshot_size = "4k"\n' "$shots" >measure-data/config/settings.toml
limited 300 "$program" --script "$(dirname "$script")/model-view.script" --data-dir measure-data measure/cube.stl
[ "$(sides shots/cube\ view.png | cut -dx -f1)" = 3840 ]
grep -q 'unit = "mm"' measure-data/config/progress.toml
echo "The script measured a model and saved a view of it"
rm -rf moving
mkdir -p moving
cp "$corpus/animated/BoxAnimated.glb" "moving/1 box.glb"
cp "$corpus/animated/Fox.glb" "moving/2 fox.glb"
cp "$corpus/animated/AnimatedMorphCube.glb" "moving/3 cube.glb"
limited 300 "$program" --script "$(dirname "$script")/model-clips.script" --data-dir data "moving/1 box.glb"
echo "The script played the animations of models"

rm -rf documents
mkdir -p documents
cp "$corpus/documents/comic.cbz" documents/1.cbz
cp "$corpus/documents/comic.cbr" documents/2.cbr
cp "$corpus/documents/comic.cb7" documents/3.cb7
cp "$corpus/documents/comic.cbt" documents/4.cbt
cp "$corpus/documents/comic4.rar" documents/5.rar
cp "$corpus/documents/pages.pdf" documents/6.pdf
cp "$corpus/documents/locked.pdf" documents/7.pdf
limited 300 "$program" --script "$(dirname "$script")/documents.script" --data-dir data documents
echo "The script read comics and a PDF"

rm -rf menu
mkdir -p menu
python=$(command -v python3 || command -v python)
"$python" "$(dirname "$script")/gif.py" menu/1.gif 24
cp "$corpus/a.jpg" menu/2.jpg
cp "$corpus/../crates/fm-video/tests/clip.mp4" menu/3.mp4
cp "$corpus/../crates/fm-video/tests/song.mp3" menu/4.mp3
cp "$corpus/models/spheres.glb" menu/5.glb
limited 300 "$program" --script "$(dirname "$script")/menu.script" --data-dir data menu/1.gif
echo "The script opened the menu of each kind of file"

rm -rf deep side
mkdir -p deep/One/Two/Three/Four/Five deep/One/Two/Three/More deep/Other
cp "$corpus/a.jpg" "$corpus/b.jpg" deep/One/Two/Three/Four/Five
deep=$PWD/deep
if [ "${RUNNER_OS:-}" = Windows ]; then
  deep=$(cygpath -m "$deep")
fi
sed "s|@deep@|$deep|" "$(dirname "$script")/sidebar-1.script" >sidebar-1.script
limited 300 "$program" --script sidebar-1.script --data-dir side deep/One/Two/Three/Four/Five
limited 300 "$program" --script "$(dirname "$script")/sidebar-2.script" --data-dir side deep/One/Two/Three/Four/Five
tr -d '\n' <side/config/state.toml | grep -q 'pinned = .*deep.*deep/One/Two.*deep/Other'
echo "The script used the tree and the pins of the sidebar"

rm -rf kinds
mkdir -p kinds/Holiday
cp "$corpus/a.jpg" "$corpus/b.jpg" "$corpus/c.png" kinds/Holiday
cp "$corpus/a.jpg" "kinds/A photo with a name that does not fit below its cell.jpg"
cp "$corpus/turned.webp" kinds/tall.webp
cp "$corpus/../crates/fm-video/tests/clip.mp4" kinds/film.mp4
cp "$corpus/../crates/fm-video/tests/song.mp3" kinds/song.mp3
cp "$corpus/documents/pages.pdf" kinds/pages.pdf
cp "$corpus/documents/comic.cbz" kinds/comic.cbz
cp "$corpus/models/spheres.glb" kinds/model.glb
cp "$corpus/photo.dng" kinds/raw.dng
cp "$corpus/animated.gif" kinds/moving.gif
printf '\377\330\377\340 no picture follows' >kinds/damaged.jpg
if [ "${RUNNER_OS:-}" = Windows ]; then
  cp "$corpus/b.jpg" kinds/cloud.jpg
  attrib +O 'kinds\cloud.jpg'
fi
limited 300 "$program" --script "$(dirname "$script")/cells.script" --data-dir data kinds
echo "The script looked at the texts of cells"

# With a quote in front of a path that has a space, `~` and an address. Nothing listens on port 1.
rm -rf going
mkdir -p "going/Vol 1" "going/vol 2" "going/Vol 10"
cp "$corpus/a.jpg" "going/Vol 1/one.jpg"
cp "$corpus/a.jpg" "going/vol 2/two.jpg"
cp "$corpus/a.jpg" "going/Vol 10/ten.jpg"
if [ "${RUNNER_OS:-}" = Windows ]; then
  going=$(cygpath -w "$PWD/going")
  home=$(cygpath -w "$USERPROFILE" | sed 's|\\| / |g; s|: / |:\\ / |')
else
  going=$PWD/going
  home="/${HOME//\// / }"
fi
sed "s|@going@|${going//\\/\\\\}|; s|@home@|${home//\\/\\\\}|" "$(dirname "$script")/going.script" >going.script
limited 300 "$program" --script going.script --data-dir data "going/Vol 1"
grep -q 'Vol 10' data/config/state.toml
echo "The script went to folders by path"

# Last, since the windows of other programs stay in front.
rm -rf outside bin opened.txt
mkdir -p outside/sub bin
cp "$corpus/a.jpg" "$corpus/b.jpg" outside
echo "a few words" >outside/notes.txt
printf '@echo ran > "%%~dp0ran.txt"\r\n' >outside/run.bat
printf '#!/bin/sh\necho ran > "$(dirname "$0")/ran.txt"\n' >outside/run.sh
chmod +x outside/run.sh
# The virtual screen of Linux has neither an editor nor a file manager, so this notes what is asked.
printf '#!/bin/sh\necho "$1" >> "%s/opened.txt"\n' "$PWD" >bin/xdg-open
chmod +x bin/xdg-open
script=$(dirname "$script")/browser-menu.script
cp "$script" browser-menu.script
# macOS draws no frame for a window that others cover.
[ "${RUNNER_OS:-}" = macOS ] || echo "shot 34-program.png" >>browser-menu.script
if [ "${RUNNER_OS:-}" = Windows ]; then
  explorer=$(cygpath -w "$(dirname "$script")/explorer.ps1")
  powershell -NoProfile -ExecutionPolicy Bypass -File "$explorer" "$(cygpath -w "$PWD/outside")"
fi
PATH="$PWD/bin:$PATH" limited 300 "$program" --script browser-menu.script --data-dir data outside
if [ -e outside/ran.txt ]; then
  echo "A script in the folder was run"
  exit 1
fi
case "${RUNNER_OS:-}" in
  Linux)
    cat opened.txt
    grep -q '/outside/notes.txt$' opened.txt
    grep -q '/outside$' opened.txt
    if grep -q 'run\.' opened.txt; then exit 1; fi
    ;;
  Windows)
    tasklist | grep -i notepad
    chosen=$(powershell -NoProfile -ExecutionPolicy Bypass -File "$explorer")
    echo "$chosen"
    grep -q 'Chosen: .*outside.run\.' <<<"$chosen"
    taskkill //F //IM notepad.exe || true
    ;;
  macOS)
    sleep 5
    pgrep -l TextEdit
    chosen=$(limited 30 osascript -e 'tell application "Finder" to get POSIX path of (item 1 of (get selection) as alias)' || true)
    echo "Chosen in Finder: $chosen"
    grep -q '/outside/run.sh$' <<<"$chosen"
    pkill TextEdit || true
    ;;
esac
echo "The script used the menu and other programs"
