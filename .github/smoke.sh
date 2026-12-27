#!/usr/bin/env bash
# Usage: smoke.sh <program>
# Opens pictures of the corpus in a real window and checks the timing file of each start.
set -euo pipefail

program=$1
corpus=$(dirname "$0")/../corpus
out=$(dirname "$0")/../target/smoke
mkdir -p "$out"
summary=${GITHUB_STEP_SUMMARY:-/dev/null}

{
  echo "| ${RUNNER_OS:-This system}, ms since start | file read | preview | fit | device | first present |"
  echo "| --- | --- | --- | --- | --- | --- |"
} | tee -a "$summary"
# The first start on a runner also loads the drivers from disk, so one file is opened again.
for picture in a.jpg b.jpg c.png a.jpg; do
  timing="$out/$picture.json"
  rm -f "$timing"
  "$program" "$corpus/$picture" --exit-after-first-frame --timing-json "$timing"
  jq -e 'length == 6 and all(.[]; . != null)' "$timing" >/dev/null || {
    echo "$picture: a mark is missing in $(cat "$timing")"
    exit 1
  }
  jq -r --arg picture "$picture" \
    '[$picture, .file_read, .preview_ready, .fit_ready, .device_ready, .first_present]
     | "| " + (map(tostring) | join(" | ")) + " |"' "$timing" | tr -d '\r' | tee -a "$summary"
done

if "$program" "$corpus/missing.jpg" --exit-after-first-frame; then
  echo "A missing file was opened"
  exit 1
fi

# The window on the virtual screen has to look like the reference of the tests.
if [ "${RUNNER_OS:-}" = Linux ]; then
  "$program" "$corpus/a.jpg" &
  trap 'kill $!' EXIT
  sleep 5
  import -window root -crop 1200x800+0+0 +repage "$out/window.png"
  reference=$(dirname "$0")/../crates/fm-shell/tests/reference/a-1200x800.png
  # JPEG decoders differ by a few steps, which is below the 3% allowed here.
  different=$(compare -metric AE -fuzz 3% "$out/window.png" "$reference" "$out/difference.png" 2>&1) || true
  echo "Pixels of the window that differ from the reference: $different"
  awk -v n="${different%% *}" 'BEGIN { exit !(n ~ /^[0-9]/ && n + 0 <= 960) }'
fi
