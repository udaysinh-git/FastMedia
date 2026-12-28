#!/usr/bin/env bash
# Copies files from the program to the file manager and back, after transfer.script has copied
# desk/a.jpg. Called by smoke.sh in target/smoke with the program and the folder of the scripts.
# There is no file manager in the Linux job.
set -euo pipefail
program=$1
scripts=$2
rm -rf outside inside copied
mkdir outside inside
case "$(uname -s)" in
  MINGW* | MSYS*)
    shell() { powershell -NoProfile -ExecutionPolicy Bypass -File "$scripts/clipboard.ps1" "$@"; }
    shell paste outside
    cmp desk/a.jpg outside/a.jpg
    cp desk/to/b.png outside/c.png
    shell copy outside/c.png &
    for _ in $(seq 60); do
      if [ -e copied ]; then break; fi
      sleep 1
    done
    ;;
  Darwin)
    found=$(osascript -e 'POSIX path of (the clipboard as «class furl»)')
    echo "The clipboard has $found"
    [[ $found == */desk/a.jpg ]]
    cp desk/to/b.png outside/c.png
    osascript -e "set the clipboard to POSIX file \"$PWD/outside/c.png\""
    # Tells whose fault it is when the program then pastes nothing.
    found=$(osascript -e 'POSIX path of (the clipboard as «class furl»)')
    echo "The clipboard has $found"
    [[ $found == */outside/c.png ]]
    ;;
  *) exit 0 ;;
esac
"$program" --script "$scripts/clipboard.script" --data-dir data inside
cmp outside/c.png inside/c.png
echo "Files went to the file manager and back"
