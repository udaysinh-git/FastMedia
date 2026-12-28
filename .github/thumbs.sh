#!/usr/bin/env bash
# Usage: thumbs.sh, on a runner with any of the three systems.
# Starts a copyparty on port 3930 that makes thumbnails, for crates/fm-net/tests/thumbs.rs and
# crates/fm-engine/tests/remote_thumbs.rs, and names it in $GITHUB_ENV.
#   /shots    200 photos of 6 megapixels, with their thumbnails in the cache of the server
#   /cold     60 of them, without
#   /mixed    pictures, a film, a song, folders, and names that are hard to write down
#   /plain    the same without thumbnails, and a film of 50 MB
#   /private  a copy of /mixed for an account, whose password ends with the runner
#   /films    a film of 90 seconds with subtitles beside it, for crates/fm-shell/tests/server_film.rs
# On Linux it also makes two folders for the SFTP server of servers.sh: 60 of the photos, each with a
# preview of 160 x 120 as a camera writes it, and 10,000 empty files.
set -euo pipefail

version=1.20.29
root=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d "${RUNNER_TEMP:-/tmp}/thumbs.XXXXXX")
if command -v cygpath >/dev/null; then
  root=$(cygpath -m "$root")
  work=$(cygpath -m "$work")
fi
if ! command -v ffprobe >/dev/null; then
  case "$(uname -s)" in
    Linux) sudo apt-get install -y ffmpeg >/dev/null ;;
    Darwin) brew install ffmpeg >/dev/null ;;
    *) choco install ffmpeg -y --no-progress >/dev/null ;;
  esac
fi
ffmpeg -version | head -n 1
cd "$work"

python=$(command -v python3 || command -v python)
"$python" -m venv venv
bin=venv/bin
[ -d "$bin" ] || bin=venv/Scripts
"$bin/python" -m pip install --quiet "copyparty==$version" Pillow

mkdir -p shots cold mixed/album mixed/empty films/subs
ffmpeg -hide_banner -loglevel error -nostdin -y -f lavfi \
  -i "testsrc2=size=640x360:rate=24:duration=90,noise=alls=30:allf=t" -pix_fmt yuv420p -g 48 \
  -c:v libx264 -preset ultrafast -b:v 2M -maxrate 2M -bufsize 2M -movflags +faststart films/film.mp4
printf '1\n00:00:01,000 --> 00:01:20,000\nHello\n' | tee films/film.srt films/film.de.srt >films/subs/late.srt
"$bin/python" - <<'PY'
from PIL import Image, ImageDraw

base = Image.effect_noise((750, 500), 40).resize((3000, 2000)).convert("RGB")
for n in range(200):
    shot = Image.blend(base, Image.new("RGB", base.size, (n, 255 - n, n * 7 % 256)), 0.5)
    ImageDraw.Draw(shot).ellipse((n * 10, 400, n * 10 + 900, 1300), fill=(255 - n, n, 90))
    shot.save(f"shots/IMG_{n:04}.jpg", quality=85)
PY
cp shots/IMG_00[0-5]?.jpg cold/
corpus=$root/corpus
cp "$corpus"/{a.jpg,b.jpg,c.png,turned.webp,tiles.tif,rgb.psd,photo.cr2,photo.dng} mixed/
cp "$corpus/c.png" mixed/a.png
cp "$corpus/a.jpg" "mixed/Sommer & 100% ü #1.jpg"
cp "$corpus/b.jpg" mixed/album/cover.jpg
cp "$corpus/a.jpg" mixed/album/1.jpg
cp "$root"/crates/fm-video/tests/{clip.mp4,song.mp3} mixed/
echo "no picture" >mixed/broken.jpg
cp -r mixed plain
cp -r mixed private
head -c 52428800 /dev/zero >plain/large.mp4

if [ "$(uname -s)" = Linux ]; then
  sftp=$(mktemp -d /tmp/thumbs.XXXXXX)
  mkdir "$sftp/shots" "$sftp/many"
  "$bin/python" - "$sftp" <<'PY'
import io, pathlib, struct, sys
from PIL import Image

sftp = pathlib.Path(sys.argv[1])
for path in pathlib.Path("cold").glob("*.jpg"):
    jpeg = path.read_bytes()
    preview = io.BytesIO()
    Image.open(path).resize((160, 107)).save(preview, "jpeg")
    preview = preview.getvalue()
    tag = lambda number, value: struct.pack("<HHII", number, 4, 1, value)
    tiff = b"II*\0" + struct.pack("<I", 8)
    tiff += struct.pack("<H", 0) + struct.pack("<I", 14)
    tiff += struct.pack("<H", 2) + tag(0x201, 44) + tag(0x202, len(preview)) + struct.pack("<I", 0)
    block = b"Exif\0\0" + tiff + preview
    exif = b"\xff\xe1" + struct.pack(">H", len(block) + 2) + block
    (sftp / "shots" / path.name).write_bytes(jpeg[:2] + exif + jpeg[2:])
for n in range(10_000):
    (sftp / "many" / f"note {n:05}.txt").touch()
PY
  chmod -R a+rX "$sftp"
  {
    echo "FM_TEST_SFTP_SHOTS=$sftp/shots"
    echo "FM_TEST_SFTP_MANY=$sftp/many"
  } >>"$GITHUB_ENV"
fi

password=$(openssl rand -hex 16)
echo "::add-mask::$password"
(
  umask 077
  {
    printf '[global]\n  i: 127.0.0.1\n  p: 3930\n  http-only\n  e2dsa\n  e2ts\n'
    printf '[accounts]\n  viewer: %s\n' "$password"
    for name in shots cold mixed films; do
      printf '[/%s]\n  %s/%s\n  accs:\n    r: *\n' "$name" "$work" "$name"
    done
    printf '[/plain]\n  %s/plain\n  accs:\n    r: *\n  flags:\n    dthumb\n' "$work"
    printf '[/private]\n  %s/private\n  accs:\n    r: viewer\n' "$work"
  } >thumbs.conf
)
PYTHONUTF8=1 nohup "$bin/python" -m copyparty -c thumbs.conf >thumbs.log 2>&1 </dev/null &

server=http://127.0.0.1:3930
for _ in $(seq 60); do
  curl -fs -o /dev/null "$server/shots/?ls" && break
  sleep 0.5
done
# A folder as ZIP file with thumbnails instead of the files. The server keeps them.
curl -fsS -o shots.zip "$server/shots/?zip&wf&nodot" || { cat thumbs.log >&2; exit 1; }
ls -l shots.zip shots/IMG_0000.jpg

{
  echo "FM_TEST_THUMBS=copyparty://127.0.0.1:3930"
  echo "FM_TEST_THUMBS_PASSWORD=$password"
} >>"$GITHUB_ENV"
