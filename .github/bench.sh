#!/usr/bin/env bash
# Usage: bench.sh <program> <files of bench-files.py>
# Measures the thumbnails of a folder of each kind and of a mixed one. bench-limits.sh looks at the times.
set -euo pipefail

program=$1
files=$2
here=$(cd "$(dirname "$0")" && pwd)
corpus=$here/../corpus
out=$here/../target/bench
summary=${GITHUB_STEP_SUMMARY:-/dev/null}
rm -rf "$out"
mkdir -p "$out"
work=$out/files
cp -R "$files" "$work"
rm -rf "$work/source"

# copies <folder> <count>
copies() {
  local first
  for first in "$work/$1"/a.*; do
    for number in $(seq 2 "$2"); do
      cp "$first" "$work/$1/$number.${first##*.}"
    done
  done
}
copies jpg-24mp 60
copies jpg-12mp 60
copies jpg-12mp-progressive 40
copies jpg-2mp 200
copies png-12mp 16
copies png-2mp 60
copies webp-8mp 20
copies tif-6mp 20
copies jxl-6mp 12
copies avif-12mp 12
copies heic-12mp 12
copies heic-12mp-tiles 12
copies jpg-24mp-plain 60
copies jpg-12mp-plain 60
for film in "$work"/{film,phone}-*; do copies "$(basename "$film")" 10; done

mkdir -p "$work/song" "$work/corpus" "$work/mixed"
for number in $(seq 1 20); do cp "$here/../crates/fm-video/tests/song.mp3" "$work/song/$number.mp3"; done
for number in $(seq 1 4); do
  for file in "$corpus"/*.*; do
    case $file in *.toml | *.py) continue ;; esac
    cp "$file" "$work/corpus/$number-$(basename "$file")"
  done
done
for folder in "$work"/{jpg,png,webp,tif,jxl,avif,heic,film}-*; do
  name=$(basename "$folder")
  for file in "$folder"/{a,2,3,4,5}.*; do cp "$file" "$work/mixed/$name-$(basename "$file")"; done
done

# measure <name> <folder> [options]
measure() {
  local name=$1 folder=$2
  shift 2
  echo "== $name"
  "$program" --bench-thumbs "$work/$folder" --json "$out/$name.json" "$@" | cat
}
for folder in "$work"/*; do
  name=$(basename "$folder")
  case $name in
    large) measure "$name" "$name" --limit 100 ;;
    *) measure "$name" "$name" --runs 2 ;;
  esac
done
measure mixed-640 mixed --size 640

# A folder as people have them: a thousand pictures, most of them from a camera or a phone.
mkdir "$work/pictures"
# many <folder> <count>
many() {
  local first number
  for first in "$work/$1"/a.*; do
    for number in $(seq 1 "$2"); do
      # Another name for the same bytes, since the disks of the runners are small.
      ln "$first" "$work/pictures/$number-$1.${first##*.}"
    done
  done
}
many jpg-12mp-plain 350
many jpg-12mp 150
many jpg-24mp-plain 150
many jpg-2mp 150
many heic-12mp-tiles 100
many png-2mp 60
many webp-8mp 40
measure pictures pictures --runs 2
for threads in 1 2 3 4; do measure "pictures-$threads" pictures --threads "$threads"; done
measure mixed-one-thread mixed --threads 1
measure jpg-24mp-one-thread jpg-24mp --threads 1
measure jpg-24mp-160 jpg-24mp --size 160

# Folders of a thousand files in a real window. The runners have no GPU, so times of copies and
# frames are those of a software driver.
mkdir "$work/thousand"
for number in $(seq 1 1000); do cp "$work/jpg-2mp/a.jpg" "$work/thousand/$number.jpg"; done
for folder in thousand jpg-24mp mixed; do
  echo "== window $folder"
  "$program" --bench-window "$work/$folder" --runs 3 --json "$out/window-$folder.json" | cat ||
    echo "no window for $folder"
done

# The first visit to a folder that was read while the one above it was open.
mkdir -p "$work/ahead/photos"
cp -R "$work/thousand" "$work/ahead/photos/thousand"
"$program" --bench-window "$work/ahead/photos/thousand" --ahead --runs 3 --json "$out/window-ahead.json" | cat ||
  echo "no window for the work ahead"

# storage.thumbnails_mb limits the store: the same work with the default and with 1 MB.
mkdir -p "$work/empty"
for limit in 1024 1; do
  data=$work/data-$limit
  mkdir -p "$data/config"
  printf '[storage]\nthumbnails_mb = %s\n' "$limit" >"$data/config/settings.toml"
  "$program" --bench-window-pass limited "$work/thousand" "$work/empty" "$data" "$out/limited.txt" | cat || true
  echo "With a limit of $limit MB the store has $(du -sk "$data/cache/thumbs" | cut -f1) KB"
done
rm -rf "$work"

{
  echo "### Thumbnails, ${RUNNER_OS:-this system}"
  echo
  echo "| folder | run | files | failed | at once | per second | ms p50 | ms p95 | slowest steps, ms p50 |"
  echo "| --- | --- | --- | --- | --- | --- | --- | --- | --- |"
  for json in "$out"/*.json; do
    case $json in */window-*) continue ;; esac
    jq -r --arg name "$(basename "$json" .json)" '
      .runs[] as $run | $run.types | to_entries
      | ((map(.value.files) | add) // 0) as $files | ((map(.value.failed) | add) // 0) as $failed
      | (if length == 1 then .[0].value else null end) as $only
      | ($only | if . then .steps_ms | to_entries | sort_by(-.value.p50) | .[:4]
          | map("\(.key) \(.value.p50 * 10 | round / 10)") | join(", ") else "" end) as $steps
      | "| \($name) | \($run.run) | \($files) | \($failed) | \($run.at_once) | \($run.per_second) | \($only.ms.p50 // "") | \($only.ms.p95 // "") | \($steps) |"
    ' "$json" | tr -d '\r'
  done
  echo
  echo "| window | pass | cells | plates ms | first ms | all something ms | all sharp ms | again something ms | again sharp ms | store files | store MB | thread ms | copy ms p50 | p95 | wakes | egui passes | frames | scroll late | work p95 |"
  echo "| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |"
  for json in "$out"/window-*.json; do
    [ -e "$json" ] || continue
    jq -r --arg name "$(basename "$json" .json)" '
      .passes[] | [$name, .pass, .open.cells, .open.plates_ms, .open.first_picture_ms, .open.all_something_ms, .open.all_sharp_ms,
        .again.all_something_ms, .again.all_sharp_ms, .open.store_files, (.open.store_bytes / 1e5 | round / 10), .open.thread_ms,
        .open.copy_ms.p50, .open.copy_ms.p95, .open.wakes, .open.egui_passes, .open.frames,
        "\(.scroll.late) of \(.scroll.frames)", .scroll.work_ms.p95]
      | "| " + (map(tostring) | join(" | ")) + " |"
    ' "$json" | tr -d '\r'
  done
  echo
  echo "| made ahead | thumbnails | busy ms | thread ms | MB read | store MB |"
  echo "| --- | --- | --- | --- | --- | --- |"
  if [ -e "$out/window-ahead.json" ]; then
    jq -r '.passes[] | [.pass, .index.made, .index.busy_ms, .index.thread_ms, (.index.media_bytes / 1e5 | round / 10),
      (.index.store_bytes / 1e5 | round / 10)] | "| " + (map(tostring) | join(" | ")) + " |"' "$out/window-ahead.json" | tr -d '\r'
  fi
  echo
  echo "Files without a thumbnail:"
  echo
  jq -r '.runs[0].failures[] | "- \(.[0]): \(.[1])"' "$out"/large.json "$out"/corpus.json "$out"/mixed.json | tr -d '\r'
} | tee "$out/summary.md" >>"$summary"
cat "$out/summary.md"
