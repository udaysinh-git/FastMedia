#!/usr/bin/env bash
# Usage: films.sh <ffmpeg> <folder>
# Makes short films of several codecs for the timing test of crates/fm-video/tests/films.rs.
set -euo pipefail

ffmpeg=$1
out=$2
mkdir -p "$out"

# make <name> <size> <options of the encoder...>
make() {
  local name=$1 size=$2
  shift 2
  # The noise gives key frames about as many bits as those of a real film.
  "$ffmpeg" -hide_banner -loglevel error -nostdin -y \
    -f lavfi -i "testsrc2=size=$size:rate=24:duration=3,noise=alls=10:allf=t" \
    -pix_fmt yuv420p -g 24 "$@" "$out/$name"
}

for size in 1920x1080 3840x2160; do
  name=${size#*x}p
  make "h264-$name.mp4" $size -c:v libx264 -preset ultrafast -bf 2 -crf 23
  make "hevc-$name.mkv" $size -c:v libx265 -preset ultrafast -x265-params log-level=none -crf 25
  make "av1-$name.mp4" $size -c:v libsvtav1 -preset 12 -crf 35
done
make "mpeg2-1080p.ts" 1920x1080 -c:v mpeg2video -b:v 15M
make "mpeg4-1080p.avi" 1920x1080 -c:v mpeg4 -b:v 8M
make "vp9-1080p.webm" 1920x1080 -c:v libvpx-vp9 -deadline realtime -cpu-used 8 -row-mt 1 -b:v 6M
# HDR, pixels that are not square, a phone held upright, and a black beginning.
make "hdr-1080p.mkv" 1920x1080 -pix_fmt yuv420p10le -c:v libx265 -preset ultrafast \
  -color_primaries bt2020 -color_trc smpte2084 -colorspace bt2020nc \
  -x265-params log-level=none:colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc
make "wide-576p.mp4" 720x576 -vf setsar=64/45 -c:v libx264 -preset ultrafast
make "intro-1080p.mp4" 1920x1080 -c:v libx264 -preset ultrafast -g 12 \
  -vf "drawbox=c=black:t=fill:enable='lt(t,0.45)'"
"$ffmpeg" -hide_banner -loglevel error -nostdin -y -display_rotation 90 \
  -i "$out/h264-1080p.mp4" -c copy "$out/turned-1080p.mp4"
ls -l "$out"
