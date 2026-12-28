#!/usr/bin/env bash
# Usage: start.sh <linux|windows|macos> <program> [<program of before>]
# Measures starts with a picture and with the folder of the settings: cold, when everything has to
# come from the disk, and warm. Two programs take turns on the same computer. Fails when the start
# of <program> takes longer than bench-limits.json allows.
set -euo pipefail

system=$1
here=$(cd "$(dirname "$0")" && pwd)
corpus=$here/../corpus
out=$here/../target/start
summary=${GITHUB_STEP_SUMMARY:-/dev/null}
rounds=${ROUNDS:-11}
rm -rf "$out"
mkdir -p "$out/pictures" "$out/marks"

names=(now)
programs=("$(cd "$(dirname "$2")" && pwd)/$(basename "$2")")
if [ -n "${3:-}" ]; then
  names+=(before)
  programs+=("$(cd "$(dirname "$3")" && pwd)/$(basename "$3")")
fi
for number in $(seq 1 60); do
  for picture in a.jpg b.jpg c.png; do cp "$corpus/$picture" "$out/pictures/$number-$picture"; done
done
# mixed <path>: as the program wants it
mixed() { if command -v cygpath >/dev/null; then cygpath -m "$1"; else echo "$1"; fi; }

# Everything that the system keeps in memory of files goes.
forget() {
  case $system in
    windows) powershell -NoProfile -ExecutionPolicy Bypass -File "$(cygpath -w "$here/start-forget.ps1")" ;;
    linux) sync && sudo sh -c 'echo 3 >/proc/sys/vm/drop_caches' ;;
    macos) sync && sudo purge ;;
  esac
}

# one <name> <program> <cold|warm> <round> <picture|folder>
one() {
  local file=$out/marks/$1.$3.$5.$4.json picture=()
  [ "$5" = folder ] || picture=("$(mixed "$out/pictures/1-a.jpg")")
  if [ "$3" = cold ]; then
    forget
  else
    # The last cold start, perhaps of the other program, has left only its own files in memory.
    "$2" --measure-start "$(mixed "$file.first")" -- ${picture[@]+"${picture[@]}"} | cat
    rm -f "$file.first"
  fi
  "$2" --measure-start "$(mixed "$file")" -- ${picture[@]+"${picture[@]}"} | cat
  [ -s "$file" ] || {
    echo "$1, $3, $5: the start has left no marks"
    exit 1
  }
  tr -d '\r' <"$file" >"$file.new" && mv "$file.new" "$file"
}

for index in "${!names[@]}"; do
  # As in the zip file: the folder beside the program holds the settings and the thumbnails.
  data=$(dirname "${programs[index]}")/data
  rm -rf "$data"
  mkdir -p "$data/config"
  printf '[browser]\nstart = "%s"\n' "$(mixed "$out/pictures")" >"$data/config/settings.toml"
  # Fills the store of thumbnails.
  one "${names[index]}" "${programs[index]}" warm 0 folder
  rm "$out/marks/${names[index]}.warm.folder.0.json"
done
for round in $(seq 1 "$rounds"); do
  for what in picture folder; do
    for heat in cold warm; do
      for index in "${!names[@]}"; do
        # Each goes first in half of the rounds.
        [ $((round % 2)) = 0 ] || index=$((${#names[@]} - 1 - index))
        one "${names[index]}" "${programs[index]}" "$heat" "$round" "$what"
      done
    done
  done
done

# medians <name> <cold|warm> <picture|folder>: one object with the median of each mark
medians() {
  jq -s 'map(to_entries) | add | group_by(.key)
    | map({key: .[0].key, value: (map(.value | numbers) | sort | if length == 0 then null else .[(length - 1) / 2 | floor] end)})
    | from_entries' "$out/marks/$1.$2.$3".*.json
}
for heat in cold warm; do
  for what in picture folder; do
    for name in "${names[@]}"; do medians "$name" "$heat" "$what" >"$out/$name.$heat.$what.json"; done
    {
      echo
      echo "### Start, $heat, with a $what: $system, median of $rounds, ms since the process was made"
      echo
      if [ ${#names[@]} = 2 ]; then
        echo "| | before | now |"
        echo "| --- | --- | --- |"
        jq -rn --slurpfile now "$out/now.$heat.$what.json" --slurpfile before "$out/before.$heat.$what.json" \
          '$now[0] + $before[0] | keys[] | {mark: ., before: $before[0][.], now: $now[0][.]}' |
          jq -rs 'map(select(.now != null or .before != null)) | sort_by(.now)[] | "| \(.mark) | \(.before) | \(.now) |"'
      else
        echo "| | now |"
        echo "| --- | --- |"
        jq -r 'to_entries | map(select(.value != null)) | sort_by(.value)[] | "| \(.key) | \(.value) |"' "$out/now.$heat.$what.json"
      fi
    } | tr -d '\r' | tee -a "$summary"
  done
done

echo
echo "Slow steps in the last starts, and the libraries: when, what, how long, in ms"
for heat in cold warm; do
  for what in picture folder; do
    for name in "${names[@]}"; do
      file=$out/marks/$name.$heat.$what.$rounds.slow
      [ ! -s "$file" ] || { echo "$name, $heat, $what" && cat "$file"; }
    done
  done
done

failed=0
# check <name in bench-limits.json> <medians> <mark>
check() {
  local limit median word=ok
  limit=$(jq -r --arg system "$system" --arg name "$1" '.[$name][$system] // empty' "$here/bench-limits.json" | tr -d '\r')
  median=$(jq -r ".$3" "$out/$2.json" | tr -d '\r')
  if [ -z "$limit" ] || ! jq -en "$median != null and $median <= $limit" >/dev/null; then
    word="too slow, or not measured"
    failed=1
  fi
  echo "| $1 | $median | $limit | $word |" | tee -a "$summary"
}
printf '\n| median, ms | %s | limit | |\n| --- | --- | --- | --- |\n' "$system" | tee -a "$summary"
check "cold start, picture" now.cold.picture first_present
check "warm start, picture" now.warm.picture first_present
check "cold start, thumbnails" now.cold.folder thumbs_present
check "warm start, thumbnails" now.warm.folder thumbs_present
check "cold start, window" now.cold.folder shown
check "warm start, window" now.warm.folder shown
exit $failed
