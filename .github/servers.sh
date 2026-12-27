#!/usr/bin/env bash
# Usage: servers.sh, on a Linux runner only.
# Serves the corpus and a folder of photos over copyparty and SFTP, for crates/fm-net/tests/servers.rs
# and places.sh, and writes the addresses to $GITHUB_ENV. All logins are made up here and end with the runner.
set -euo pipefail

corpus=$(cd "$(dirname "$0")/../corpus" && pwd)
work=$(mktemp -d /tmp/servers.XXXXXX)
chmod 755 "$work"
cp -r "$corpus" "$work/corpus"
# For places.script, which goes into a folder. The tests compare the other one with the repository.
album="$work/photos/Lisbon 2025"
mkdir -p "$album"
cp "$corpus/a.jpg" "$album/1.jpg"
cp "$corpus/b.jpg" "$album/2.jpg"
cp "$corpus/c.png" "$album/3.png"
cp "$corpus/../crates/fm-video/tests/clip.mp4" "$album/4.mp4"
cp "$corpus/a.jpg" "$work/photos/cover.jpg"
chmod -R a+rX "$work/corpus" "$work/photos"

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
  cat "$work"/*.log >&2 || true
  return 1
}

copyparty_password=$(secret)
python3 -m venv "$work/venv"
"$work/venv/bin/pip" install --quiet copyparty==1.20.29
(
  umask 077
  cat >"$work/copyparty.conf" <<EOF
[global]
  i: 127.0.0.1
  p: 3923
[accounts]
  viewer: $copyparty_password
[/corpus]
  $work/corpus
  accs:
    r: viewer
[/photos]
  $work/photos
  accs:
    r: viewer
EOF
)
nohup "$work/venv/bin/copyparty" -c "$work/copyparty.conf" >"$work/copyparty.log" 2>&1 &
wait_for 3923

sudo apt-get install -y openssh-server >/dev/null
sftp_password=$(secret)
sudo useradd --create-home viewer
echo "viewer:$sftp_password" | sudo chpasswd
ssh-keygen -q -t ed25519 -N '' -f "$work/host_key"
ssh-keygen -q -t ed25519 -N '' -f "$work/user_key"
sudo install -d -m 700 -o viewer -g viewer /home/viewer/.ssh
sudo install -m 600 -o viewer -g viewer "$work/user_key.pub" /home/viewer/.ssh/authorized_keys
sudo mkdir -p /run/sshd
cat >"$work/sshd_config" <<EOF
ListenAddress 127.0.0.1
Port 2222
HostKey $work/host_key
PidFile $work/sshd.pid
PasswordAuthentication yes
KbdInteractiveAuthentication no
UsePAM no
Subsystem sftp internal-sftp
EOF
sudo chown root "$work/host_key"
sudo /usr/sbin/sshd -f "$work/sshd_config" -E "$work/sshd.log"
wait_for 2222

{
  echo "FM_TEST_COPYPARTY=copyparty://127.0.0.1/corpus"
  echo "FM_TEST_COPYPARTY_PASSWORD=$copyparty_password"
  echo "FM_TEST_SFTP=sftp://viewer@127.0.0.1:2222$work/corpus"
  echo "FM_TEST_SFTP_PASSWORD=$sftp_password"
  echo "FM_TEST_SFTP_FOLDER=$work/photos"
  echo "FM_TEST_SFTP_KEY=$work/user_key"
  echo "FM_TEST_SFTP_HOST_KEY=$(ssh-keygen -l -f "$work/host_key.pub" | cut -d' ' -f2)"
} >>"$GITHUB_ENV"
