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
sudo useradd --create-home --password '*' holder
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

# Windows shares, with signing required as Windows 11 and domain controllers do.
sudo apt-get install -y samba >/dev/null
sudo systemctl stop smbd nmbd || true
smb_password=$(secret)
mkdir -p "$work/samba/desk" "$work/samba/films"
# The end of it is far away, and it takes no room on the disk.
truncate -s 4G "$work/samba/films/long.mkv"
printf 'the end' >>"$work/samba/films/long.mkv"
cat >"$work/smb.conf" <<EOF
[global]
  interfaces = 127.0.0.1/8
  bind interfaces only = yes
  smb ports = 4450
  server signing = mandatory
  server min protocol = SMB2_10
  map to guest = Bad User
  guest account = nobody
  passdb backend = tdbsam:$work/samba/passdb.tdb
  private dir = $work/samba
  state directory = $work/samba
  cache directory = $work/samba
  lock directory = $work/samba
  pid directory = $work/samba
  log file = $work/samba.log
  load printers = no
  disable spoolss = yes
[public]
  comment = For everybody
  path = $work/cloud
  force user = $USER
  guest ok = yes
  read only = yes
[media]
  path = $work/samba
  valid users = viewer
  force user = $USER
  read only = no
EOF
printf '%s\n%s\n' "$smb_password" "$smb_password" | sudo smbpasswd -c "$work/smb.conf" -s -a viewer
sudo smbd -D -s "$work/smb.conf"
wait_for 4450

# S3, with a folder of 2,500 files. The other tests write into a bucket of their own.
weed=3.97
curl -fsSL --retry 3 "https://github.com/seaweedfs/seaweedfs/releases/download/$weed/linux_amd64.tar.gz" \
  | tar -xz -C "$work" weed
s3_password=$(secret)
cat >"$work/s3.json" <<EOF
{"identities": [{"name": "viewer", "credentials": [{"accessKey": "viewer", "secretKey": "$s3_password"}],
  "actions": ["Admin", "Read", "Write", "List", "Tagging"]}]}
EOF
mkdir -p "$work/bucket-data" "$work/many/many"
nohup "$work/weed" -v=3 -logtostderr=true server -dir="$work/bucket-data" -ip=127.0.0.1 -ip.bind=127.0.0.1 -master.volumeSizeLimitMB=64 \
  -volume.max=100 -volume.port=8380 -s3 -s3.port=8333 -s3.config="$work/s3.json" \
  >"$work/weed.log" 2>&1 </dev/null &
wait_for 8333
for number in $(seq -w 2500); do echo "$number" >"$work/many/many/$number.txt"; done
export RCLONE_CONFIG_WEED_TYPE=s3 RCLONE_CONFIG_WEED_PROVIDER=SeaweedFS RCLONE_CONFIG_WEED_ENDPOINT=http://127.0.0.1:8333
export RCLONE_CONFIG_WEED_ACCESS_KEY_ID=viewer RCLONE_CONFIG_WEED_SECRET_ACCESS_KEY=$s3_password
# The filer can need a moment more than its port.
for _ in $(seq 30); do
  if "$work/rclone" mkdir weed:media 2>>"$work/weed.log"; then break; fi
  sleep 1
done
"$work/rclone" mkdir weed:desk
"$work/rclone" copy --transfers 32 "$work/many" weed:media
"$work/rclone" copy --transfers 8 "$work/corpus" weed:media/corpus

# FTPS, by a server that wants the TLS session of the commands for the data as well.
sudo apt-get install -y vsftpd >/dev/null
sudo systemctl stop vsftpd || true
sudo install -d -m 777 "$work/dock"
sudo install -d /var/run/vsftpd/empty
cat >"$work/vsftpd.conf" <<EOF
listen=YES
listen_address=127.0.0.1
listen_port=2121
background=YES
anonymous_enable=NO
local_enable=YES
write_enable=YES
local_umask=022
seccomp_sandbox=NO
secure_chroot_dir=/var/run/vsftpd/empty
pam_service_name=vsftpd
ssl_enable=YES
force_local_logins_ssl=YES
force_local_data_ssl=YES
require_ssl_reuse=YES
rsa_cert_file=$work/certificate.pem
rsa_private_key_file=$work/key.pem
xferlog_enable=YES
vsftpd_log_file=$work/vsftpd.log
EOF
sudo chown root "$work/vsftpd.conf"
sudo vsftpd "$work/vsftpd.conf"
wait_for 2121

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
  echo "FM_TEST_SMB_PASSWORD=$smb_password"
  echo "FM_TEST_SMB_DESK=$work/samba/desk"
  echo "FM_TEST_S3_PASSWORD=$s3_password"
  echo "FM_TEST_FTPS=ftps://viewer@127.0.0.1:2121$work/corpus"
  echo "FM_TEST_FTPS_DESK=$work/dock"
  echo "FM_TEST_SFTP=sftp://viewer@127.0.0.1:2222$work/corpus"
  echo "FM_TEST_SFTP_PASSWORD=$sftp_password"
  echo "FM_TEST_SFTP_FOLDER=$work/photos"
  echo "FM_TEST_SFTP_DESK=$work/shelf"
  echo "FM_TEST_SFTP_KEY=$work/user_key"
  echo "FM_TEST_SFTP_CORPUS=$work/corpus"
  echo "SSH_AUTH_SOCK=$SSH_AUTH_SOCK"
  echo "FM_TEST_SFTP_HOST_KEY=$(ssh-keygen -l -f "$work/host_key.pub" | cut -d' ' -f2)"
} >>"$GITHUB_ENV"
