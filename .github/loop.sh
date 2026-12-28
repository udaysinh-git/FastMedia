#!/usr/bin/env bash
set -uo pipefail
here=$PWD
mkdir -p target/loop/many/album target/loop/local target/loop/home/Pictures
cd target/loop
for n in $(seq -w 1 60); do
  case $((10#$n % 3)) in
    0) cp $here/corpus/a.jpg "many/picture $n.jpg" ;;
    1) cp $here/corpus/b.jpg "many/picture $n.jpg" ;;
    2) cp $here/corpus/c.png "many/picture $n.png" ;;
  esac
done
cp $here/corpus/a.jpg local/a.jpg
cp $here/corpus/{a.jpg,b.jpg,c.png} home/Pictures/
run() {
  local name=$1 good=0
  shift
  for i in $(seq 1 25); do
    echo "== $name $i"
    if timeout 60 "$here/target/debug/fastmedia" --script "$here/.github/$name.script" "$@"; then good=$((good + 1)); else echo "FAILED $name $i"; fi
  done
  echo "RESULT $name: $good of 25 passed"
}
run double --data-dir data many
mkdir -p home/.config
echo 'XDG_PICTURES_DIR="$HOME/Pictures"' >home/.config/user-dirs.dirs
export HOME=$PWD/home XDG_CONFIG_HOME=$PWD/home/.config
run first --data-dir data2
