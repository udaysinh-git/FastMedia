#!/usr/bin/env bash
# Usage: servers.sh, on a Linux runner only.
# Serves the corpus and a folder of photos over copyparty and SFTP, for the tests of crates/fm-net and
# for places.sh, and writes the addresses to $GITHUB_ENV. All logins are made up here and end with the runner.
set -euo pipefail

work=$(mktemp -d /tmp/servers.XXXXXX)
bash "$(dirname "$0")/copyparty.sh" "$work"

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

sudo apt-get install -y openssh-server >/dev/null
sftp_password=$(secret)
sudo useradd --create-home viewer
echo "viewer:$sftp_password" | sudo chpasswd
ssh-keygen -q -t ed25519 -N '' -f "$work/host_key"
ssh-keygen -q -t ed25519 -N '' -f "$work/user_key"
sudo install -d -m 700 -o viewer -g viewer /home/viewer/.ssh
sudo install -m 600 -o viewer -g viewer "$work/user_key.pub" /home/viewer/.ssh/authorized_keys
sudo install -d -m 777 "$work/shelf"
# This user has no password, and only an agent holds the key. The configuration leads to it through
# a second server.
sudo useradd --create-home holder
ssh-keygen -q -t ed25519 -N '' -f "$work/agent_key"
sudo install -d -m 700 -o holder -g holder /home/holder/.ssh
sudo install -m 600 -o holder -g holder "$work/agent_key.pub" /home/holder/.ssh/authorized_keys
eval "$(ssh-agent -s)" >/dev/null
ssh-add -q "$work/agent_key"
rm "$work/agent_key"
mkdir -p -m 700 ~/.ssh
cat >>~/.ssh/config <<EOF
Host fm-behind
  HostName 127.0.0.1
  Port 2222
  User holder
  ProxyJump fm-gate
Host fm-gate
  HostName 127.0.0.1
  Port 2223
  User holder
EOF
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
sed -e 's/^Port .*/Port 2223/' -e 's/sshd.pid/gate.pid/' "$work/sshd_config" >"$work/gate_config"
sudo /usr/sbin/sshd -f "$work/gate_config" -E "$work/gate.log"
wait_for 2223

# A second WebDAV server beside copyparty, which speaks it on its usual ports.
rclone=1.71.0
curl -fsSL --retry 3 -o "$work/rclone.zip" "https://downloads.rclone.org/v$rclone/rclone-v$rclone-linux-amd64.zip"
unzip -q -j "$work/rclone.zip" '*/rclone' -d "$work"
mkdir -p "$work/cloud/desk"
cp -r "$work/corpus" "$work/cloud/corpus"
dav_password=$(secret)
RCLONE_USER=viewer RCLONE_PASS=$dav_password nohup "$work/rclone" serve webdav "$work/cloud" \
  --addr 127.0.0.1:3940 >"$work/rclone.log" 2>&1 </dev/null &
wait_for 3940

# One that tells everybody in the network of the runner that it is there. Its folder needs a login.
start_dir=$PWD
cd "$work"
mkdir -p home3929
{
  printf '[global]\n  i: 0.0.0.0\n  p: 3929\n  http-only\n  name: fm-party\n  zm\n  zm4\n  zms: d\n'
  printf '[accounts]\n  viewer: %s\n[/corpus]\n  %s/corpus\n  accs:\n    r: viewer\n' "$(secret)" "$work"
} >announced.conf
XDG_CONFIG_HOME="$work/home3929" nohup venv/bin/python -m copyparty -c announced.conf >announced.log 2>&1 </dev/null &
announced=$!
cd "$start_dir"
wait_for 3929

{
  echo "FM_TEST_ANNOUNCED=$announced"
  echo "FM_TEST_DAV=webdav://viewer@127.0.0.1:3940/corpus"
  echo "FM_TEST_DAV_PASSWORD=$dav_password"
  echo "FM_TEST_DAV_DESK=$work/cloud/desk"
  echo "FM_TEST_SFTP=sftp://viewer@127.0.0.1:2222$work/corpus"
  echo "FM_TEST_SFTP_PASSWORD=$sftp_password"
  echo "FM_TEST_SFTP_FOLDER=$work/photos"
  echo "FM_TEST_SFTP_DESK=$work/shelf"
  echo "FM_TEST_SFTP_KEY=$work/user_key"
  echo "FM_TEST_SFTP_CORPUS=$work/corpus"
  echo "SSH_AUTH_SOCK=$SSH_AUTH_SOCK"
  echo "FM_TEST_SFTP_HOST_KEY=$(ssh-keygen -l -f "$work/host_key.pub" | cut -d' ' -f2)"
} >>"$GITHUB_ENV"
