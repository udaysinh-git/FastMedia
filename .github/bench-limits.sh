#!/usr/bin/env bash
# Usage: bench-limits.sh <linux|windows|macos> <folder with the results of bench.sh>
# Fails when a warm folder or a cold JPEG takes longer than bench-limits.json allows. The limits
# are twice the medians that 14-fast-thumbnails-pipeline.md has for these runners.
set -euo pipefail

system=$1
results=$2
limits=$(dirname "$0")/bench-limits.json
summary=${GITHUB_STEP_SUMMARY:-/dev/null}
failed=0

# check <name> <file> <jq filter that gives a list of milliseconds>
check() {
  local limit median word=ok
  limit=$(jq -er --arg system "$system" --arg name "$1" '.[$name][$system]' "$limits" | tr -d '\r')
  if [ -e "$results/$2" ]; then
    median=$(jq -r "[$3] | map(numbers) | sort | if length == 0 then \"none\" else .[(length - 1) / 2 | floor] end" "$results/$2" | tr -d '\r')
  else
    median=none
  fi
  if [ "$median" = none ] || ! jq -en "$median <= $limit" >/dev/null; then
    word="too slow, or not measured"
    failed=1
  fi
  echo "| $1 | $median | $limit | $word |" | tee -a "$summary"
}

printf '\n| median, ms | %s | limit | |\n| --- | --- | --- | --- |\n' "$system" | tee -a "$summary"
check "warm folder, sharp" window-thousand.json '.passes[] | select(.pass == "warm") | .open.all_sharp_ms'
check "read ahead, sharp" window-ahead.json '.passes[].open.all_sharp_ms'
# Without the preview of a camera, so the photo itself is decoded.
check "cold JPEG, 24 MP" jpg-24mp-plain.json '.runs[] | select(.run == "cold") | .types.jpg.ms.p50'
check "cold JPEG, 2 MP" jpg-2mp.json '.runs[] | select(.run == "cold") | .types.jpg.ms.p50'
exit $failed
