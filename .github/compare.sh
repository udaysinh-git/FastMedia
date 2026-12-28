#!/usr/bin/env bash
# Usage: compare.sh <files> <system>
set -euo pipefail
files=$1; system=$2; out=target/bench; work=$out/files
rm -rf "$out"; mkdir -p "$work"
many() {
  mkdir -p "$work/$1"
  for first in "$files/$2"/a.*; do
    for n in $(seq 1 "$3"); do ln "$first" "$work/$1/$n-$2.${first##*.}" 2>/dev/null || cp "$first" "$work/$1/$n-$2.${first##*.}"; done
  done
}
for kind in jpg-12mp-plain:64 webp-8mp:64 tif-6mp:64 jxl-6mp:32 avif-12mp:32 heic-12mp:16 heic-12mp-tiles:32 film-h264-1080p:64 film-hevc-1080p:48 film-av1-1080p:48; do many "${kind%:*}" "${kind%:*}" "${kind#*:}"; done
for kind in jpg-12mp-plain:140 jpg-12mp:60 jpg-24mp-plain:60 jpg-2mp:60 heic-12mp-tiles:40 png-2mp:24 webp-8mp:16; do many pictures "${kind%:*}" "${kind#*:}"; done
mkdir "$work/song"; for n in $(seq 1 200); do cp crates/fm-video/tests/song.mp3 "$work/song/$n.mp3"; done
run() { # <variant> <program> [env...]
  local variant=$1 program=$2; shift 2
  env "$@" target/$program/fastmedia --bench-thumbs "$folder" ${threads:+--threads $threads} --json "$out/$name.$variant.$round.json" >/dev/null
}
variants="before now"
for round in 1 2 3 4 5; do
  for folder in "$work"/*; do
    name=$(basename "$folder")
    if [ $((round % 2)) = 1 ]; then run before before; run now dist; else run now dist; run before before; fi
  done
done
if [ "$system" = linux ]; then
  for round in 1 2 3; do
    for name in webp-8mp film-h264-1080p tif-6mp; do
      folder=$work/$name
      run noheap dist FM_HEAP=1; run noclock dist FM_CLOCK=1; run smallstack dist FM_STACK=1; run bindnow dist LD_BIND_NOW=1
      run beforebindnow before LD_BIND_NOW=1
      threads=1; run before1 before; run now1 dist
      threads=2; run before2 before; run now2 dist; threads=
    done
  done
  variants="before now noheap noclock smallstack bindnow beforebindnow before1 now1 before2 now2"
fi
for name in $(ls "$work"); do
  for variant in $variants; do
    ls "$out/$name.$variant".*.json >/dev/null 2>&1 || continue
    echo "$name $variant $(jq -r '.runs[] | select(.run != "warm") | "\(.per_second)/\([.types[].failed] | add)"' "$out/$name.$variant".*.json | tr -d '\r' | sort -n | tr '\n' ' ') p50 $(jq -r '.runs[] | select(.run != "warm") | .types[].ms.p50' "$out/$name.$variant".*.json | tr -d '\r' | sort -n | tr '\n' ' ')"
  done
done | tee "$out/summary.md"
[ "$system" = linux ] || { rm -rf "$work"; exit 0; }
{
  lscpu; cat /sys/kernel/mm/transparent_hugepage/enabled; uname -r
  sudo apt-get install -y "linux-tools-$(uname -r)" linux-tools-common >/dev/null 2>&1 || true
  sudo sysctl kernel.perf_event_paranoid=-1 kernel.kptr_restrict=0 || true
  threads=
  for name in webp-8mp film-h264-1080p; do
    folder=$work/$name; round=9
    for program in before dist; do
      echo "=== $name $program"
      head -1 /proc/stat; run "perf$program" $program; head -1 /proc/stat
      sudo perf stat -a -e cycles,instructions,task-clock,page-faults,context-switches,cpu-migrations -- target/$program/fastmedia --bench-thumbs "$folder" 2>&1 | grep -v '^|' | tail -14 || true
      sudo perf record -q -a -e cpu-clock -F 999 -o /tmp/perf.data -- target/$program/fastmedia --bench-thumbs "$folder" >/dev/null 2>&1 || true
      sudo perf report -i /tmp/perf.data --sort comm,dso --percent-limit 0.5 --stdio 2>/dev/null | head -40 || true
      sudo perf report -i /tmp/perf.data --sort dso,symbol --percent-limit 0.7 --stdio 2>/dev/null | head -60 || true
      target/$program/fastmedia --bench-thumbs "$folder" >/dev/null & sleep 0.8
      for pid in $(pgrep 'fastmedia|fm-worker'); do echo "$pid $(cat /proc/$pid/comm) $(sudo grep -E 'libav|libsw|libmpv|libx264' /proc/$pid/maps | awk '{print $6}' | sort -u | tr '\n' ' ')"; ls /proc/$pid/task | wc -l; done
      wait
    done
  done
} >"$out/perf.txt" 2>&1 || true
rm -rf "$work"
