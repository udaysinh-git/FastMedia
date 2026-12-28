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

# Colour bars for the test of crates/fm-video/tests/gpu.rs that compares two ways to draw them.
mkdir -p "$out-bars"
# Versions of FFmpeg differ in what they take the source for, so its matrix is named.
# bars <name> <matrix> <primaries> <curve> <range> <format>
bars() {
  "$ffmpeg" -hide_banner -loglevel error -nostdin -y \
    -f lavfi -i "smptehdbars=size=640x360:rate=24:duration=2" \
    -vf "scale=in_color_matrix=bt709:in_range=tv:out_color_matrix=$2:out_range=$5:flags=accurate_rnd+full_chroma_int,format=$6,setparams=colorspace=$2:color_primaries=$3:color_trc=$4:range=$5" \
    -colorspace "$2" -color_primaries "$3" -color_trc "$4" -color_range "$5" \
    -c:v libx264 -preset ultrafast -qp 4 "$out-bars/$1.mkv"
}
bars bt601-limited smpte170m smpte170m smpte170m tv yuv420p
bars bt601-full smpte170m smpte170m smpte170m pc yuv420p
bars bt709-limited bt709 bt709 bt709 tv yuv420p
bars bt709-full bt709 bt709 bt709 pc yuv420p
bars bt709-10bit bt709 bt709 bt709 tv yuv420p10le
bars bt2020-limited bt2020nc bt2020 bt2020-10 tv yuv420p10le
bars hdr-pq bt2020nc bt2020 smpte2084 tv yuv420p10le
bars hdr-hlg bt2020nc bt2020 arib-std-b67 tv yuv420p10le

# Patches of 1 to 1000 cd/m2 in PQ, seven in a row of 92 x 120 pixels, and under them the light and
# the dark skin of the ColorChecker below a white of 203 cd/m2. The numbers are the 10 bit codes.
# patches <name> <most code of a grey> <most cd/m2>
patches() {
  at="floor(X/92)+7*floor(Y/120)"
  luma=0
  number=0
  for code in 195 281 327 397 431 472 495 517 552 573 609 636 674 723; do
    [ "$code" -gt "$2" ] && code=$2
    luma="$luma+$code*eq($at,$number)"
    number=$((number + 1))
  done
  luma="$luma+gte(Y,240)*if(lt(X,320),478,377)"
  cb="if(lt(Y,120),512,if(lt(X,160),495,493))"
  cr="if(lt(Y,120),512,if(lt(X,160),528,530))"
  "$ffmpeg" -hide_banner -loglevel error -nostdin -y \
    -f lavfi -i "color=size=640x360:rate=24:duration=2,format=yuv420p10le,geq=lum='$luma':cb='$cb':cr='$cr'" \
    -color_primaries bt2020 -color_trc smpte2084 -colorspace bt2020nc -color_range tv \
    -c:v libx265 -preset ultrafast -x265-params "log-level=none:qp=4:colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc:range=limited:master-display=G(13250,34500)B(7500,3000)R(34000,16000)WP(15635,16450)L(${3}0000,1):max-cll=$3,203" \
    "$out-bars/$1.mkv"
}
patches hdr-1000 1023 1000
patches hdr-300 609 300
# The grey card, white and the brightest light in HLG.
"$ffmpeg" -hide_banner -loglevel error -nostdin -y \
  -f lavfi -i "color=size=640x360:rate=24:duration=2,format=yuv420p10le,geq=lum='if(lt(X,213),397,if(lt(X,426),721,940))':cb=512:cr=512,setparams=colorspace=bt2020nc:color_primaries=bt2020:color_trc=arib-std-b67:range=tv" \
  -color_primaries bt2020 -color_trc arib-std-b67 -colorspace bt2020nc -color_range tv \
  -c:v libx264 -preset ultrafast -qp 4 "$out-bars/hdr-hlg-levels.mkv"
ls -l "$out" "$out-bars"
