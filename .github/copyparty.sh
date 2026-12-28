#!/usr/bin/env bash
# Usage: copyparty.sh, on a runner with any of the three systems.
# Starts copyparty in the forms that people run at home, for crates/fm-net/tests/copyparty.rs and
# servers.sh, and writes the addresses to $GITHUB_ENV. All logins and keys are made up here and end
# with the runner.
#   3923  as it starts without options: HTTP and HTTPS with the certificate that comes with it
#   3924  only HTTPS, with a certificate of its own
#   3932  has an index of its files
#   3925  has the folder "desk" for writing, and nothing else. Links can be made there, and it is
#         there over FTP on port 3921
#   3926  with --usernames
#   3927  only HTTP
#   3928  blocks an address after the second wrong password
set -euo pipefail

version=1.20.29
corpus=$(cd "$(dirname "$0")/../corpus" && pwd)
work=${1:-$(mktemp -d "${RUNNER_TEMP:-/tmp}/copyparty.XXXXXX")}
if command -v cygpath >/dev/null; then
  corpus=$(cygpath -m "$corpus")
  work=$(cygpath -m "$work")
fi
chmod 755 "$work"
cd "$work"
cp -r "$corpus" corpus
# For places.script, which goes into a folder. The tests compare the other one with the repository.
album="photos/Lisbon 2025"
mkdir -p "$album"
cp "$corpus/a.jpg" "$album/1.jpg"
cp "$corpus/b.jpg" "$album/2.jpg"
cp "$corpus/c.png" "$album/3.png"
cp "$corpus/../crates/fm-video/tests/clip.mp4" "$album/4.mp4"
printf '1\n00:00:00,000 --> 00:00:30,000\nHello\n' >"$album/4.de.srt"
cp "$corpus/a.jpg" photos/cover.jpg
# Two places in one server cannot share a folder.
cp -r photos holiday
# A film of two minutes among pictures.
mkdir -p photos/trip
cp "$corpus/../crates/fm-video/tests/long.mp4" photos/trip/1.mp4
cp "$corpus/b.jpg" photos/trip/2.jpg
cp "$corpus/a.jpg" photos/trip/3.jpg
# A model with a list of materials beside it.
cp "$corpus"/models/house.{mtl,obj} photos/
chmod -R a+rX corpus photos holiday

secret() {
  local value
  value=$(openssl rand -hex 16)
  echo "::add-mask::$value" >&2
  echo "$value"
}

# wait_for <port>
wait_for() {
  for _ in $(seq 60); do
    if (exec 3<>"/dev/tcp/127.0.0.1/$1") 2>/dev/null; then return 0; fi
    sleep 0.5
  done
  echo "nothing listens on port $1" >&2
  cat ./*.log >&2 || true
  return 1
}

# The user's own rclone, with a folder and a crypt remote over another one.
if ! command -v rclone >/dev/null; then
  release=1.71.0
  case $(uname -s) in
    Linux) system=linux-amd64 ;;
    Darwin) system=osx-arm64 ;;
    *) system=windows-amd64 ;;
  esac
  curl -fsSL --retry 3 -o rclone.zip "https://github.com/rclone/rclone/releases/download/v$release/rclone-v$release-$system.zip"
  "$(command -v python3 || command -v python)" -m zipfile -e rclone.zip .
  mkdir -p programs
  mv rclone-v"$release"-*/rclone* programs/
  rm -f programs/*.1
  chmod +x programs/*
fi
mkdir -p remotes/plain/desk remotes/hidden
cp "$corpus"/{a.jpg,b.jpg} remotes/plain/
export RCLONE_CONFIG="$work/remotes/rclone.conf"
rclone=$(ls "$PWD"/programs/rclone* 2>/dev/null || command -v rclone)
if command -v cygpath >/dev/null; then rclone=$(cygpath -m "$rclone"); fi
"$rclone" config create plain alias remote="$work/remotes/plain" >/dev/null
"$rclone" config create locked crypt remote="$work/remotes/hidden" password="$(openssl rand -hex 16)" --obscure >/dev/null
"$rclone" copy "$corpus/../crates/fm-video/tests/long.mp4" locked:films

viewer=$(secret)
guest=$(secret)
python=$(command -v python3 || command -v python)
"$python" -m venv venv
bin=venv/bin
[ -d "$bin" ] || bin=venv/Scripts
"$bin/python" -m pip install --quiet "copyparty==$version" "pyftpdlib==2.0.1"

MSYS_NO_PATHCONV=1 openssl req -x509 -newkey rsa:2048 -nodes -days 30 -subj "/O=FastMedia test/CN=nas.test" \
  -addext "subjectAltName=DNS:nas.test" -keyout key.pem -out certificate.pem 2>/dev/null
(umask 077 && cat key.pem certificate.pem >server.pem)
fingerprint=$(openssl x509 -in certificate.pem -noout -fingerprint -sha256 | cut -d= -f2)

# start <port> [<option>...]
# The root of these servers belongs to nobody. The account guest may read one folder far below it.
start() {
  local port=$1
  shift
  mkdir -p "home$port"
  local volumes
  if [ "$port" = 3925 ]; then
    volumes=$(printf '[/desk]\n  %s/desk\n  accs:\n    r: guest\n    rwmd: viewer\n' "$work")
  else
    volumes=$(
      printf '[/corpus]\n  %s/corpus\n  accs:\n    r: viewer\n' "$work"
      printf '[/photos]\n  %s/photos\n  accs:\n    r: viewer\n' "$work"
      printf '[/family/holiday]\n  %s/holiday\n  accs:\n    r: guest\n' "$work"
    )
  fi
  (
    umask 077
    {
      echo "[global]"
      echo "  i: 127.0.0.1"
      echo "  p: $port"
      for option in "$@"; do echo "  $option"; done
      echo "[accounts]"
      echo "  viewer: $viewer"
      echo "  guest: $guest"
      echo "$volumes"
    } >"$port.conf"
  )
  # Each one keeps its certificate and its sessions in a folder of its own.
  XDG_CONFIG_HOME="$work/home$port" APPDATA="$work/home$port" PYTHONUTF8=1 PYTHONUNBUFFERED=1 \
    nohup "$bin/python" -m copyparty -c "$port.conf" >"$port.log" 2>&1 </dev/null &
}

start 3923
start 3924 https-only "cert: $work/server.pem"
mkdir -p desk
start 3925 "shr: /share" "ftp: 3921"
start 3926 usernames
start 3927 http-only
start 3928 "ban-pw: 1,60,60"
start 3932 e2dsa "hist: $work/index"
for port in 3923 3924 3925 3926 3927 3928 3921 3932; do wait_for "$port"; done

{
  echo "FM_TEST_COPYPARTY=copyparty://127.0.0.1/corpus"
  echo "FM_TEST_COPYPARTY_PASSWORD=$viewer"
  echo "FM_TEST_COPYPARTY_GUEST=$guest"
  echo "FM_TEST_COPYPARTY_LOG=$work/3923.log"
  echo "RCLONE_CONFIG=$RCLONE_CONFIG"
  echo "FM_TEST_RCLONE=$rclone"
  echo "FM_TEST_RCLONE_DESK=$work/remotes/plain/desk"
  echo "FM_TEST_DESK=$work/desk"
  echo "FM_TEST_COPYPARTY_CERTIFICATE=$fingerprint"
} >>"$GITHUB_ENV"
