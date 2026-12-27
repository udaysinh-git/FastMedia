#!/usr/bin/env bash
# Usage: places.sh <program>, on a Linux runner after servers.sh.
# Adds the test servers in the window and saves what it shows in target/smoke.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
program=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
out=$here/../target/smoke
mkdir -p "$out"
cd "$out"
rm -rf local places-data
mkdir -p local
cp "$here/../corpus/a.jpg" local/a.jpg
# No key store runs here, so the passwords stay in the memory of the program.
timeout 300 "$program" --script "$here/places.script" --data-dir places-data
if grep -rlF -e "$FM_TEST_COPYPARTY_PASSWORD" -e "$FM_TEST_SFTP_PASSWORD" places-data; then
  echo "A password is in a file"
  exit 1
fi
grep -q 'name = "nas"' places-data/config/connections.toml
grep -q 'host_key = "SHA256:' places-data/config/connections.toml
rm -rf places-data
