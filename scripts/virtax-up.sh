#!/usr/bin/env bash
# Installs a pinned single-node virtax on THIS host. Use a disposable server: virtax has no uninstall.
# Needs x86-64, /dev/kvm, kernel 6.17 or later, and sudo without a password.
#
#   scripts/virtax-up.sh && source .virtax/env
set -euo pipefail

VERSION=${VIRTAX_VERSION:-0.1.20}
POOL_SIZE=${POOL_SIZE:-64GiB}
DM_FLAKEY_POOL=${DM_FLAKEY_POOL:-0}
releases=https://storage.googleapis.com/virtax-releases
dir=$PWD/.virtax

fail() { echo "virtax-up: $*" >&2; exit 1; }

[[ $VERSION =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "VIRTAX_VERSION must be a release such as 0.1.20, not '$VERSION'"
[ "$(uname -sm)" = "Linux x86_64" ] || fail "needs x86-64 Linux, this is $(uname -sm)"
[ -e /dev/kvm ] || fail "/dev/kvm is missing"
sudo -n true || fail "needs sudo without a password"
[ "$(printf '%s\n' 6.17 "$(uname -r)" | sort -V | head -n 1)" = 6.17 ] || fail "kernel $(uname -r) is older than 6.17"

umask 077
mkdir -p "$dir/bin"
cd "$dir"

for file in virtax-install-linux-x86_64 vx-linux-x86_64.tar.gz SHA256SUMS; do
    curl -fsSL --retry 3 -o "$file" "$releases/releases/$VERSION/$file"
done
grep -E ' \*?(virtax-install-linux-x86_64|vx-linux-x86_64\.tar\.gz)$' SHA256SUMS >wanted.sums
[ "$(wc -l <wanted.sums)" -eq 2 ] || fail "SHA256SUMS does not name both programs"
sha256sum -c wanted.sums
install -m 755 virtax-install-linux-x86_64 bin/virtax-install
tar -xzf vx-linux-x86_64.tar.gz -C bin vx

read -r card address < <(ip -4 -json route get 1.1.1.1 | jq -r '.[0] | "\(.dev) \(.prefsrc)"')
[ -n "$card" ] && [ -n "$address" ] || fail "cannot tell which card leads outside"

# The installer reaches every node over SSH, this host included.
mkdir -p ~/.ssh
[ -f ~/.ssh/id_ed25519 ] || ssh-keygen -q -t ed25519 -N '' -f ~/.ssh/id_ed25519
grep -qxFf ~/.ssh/id_ed25519.pub ~/.ssh/authorized_keys 2>/dev/null || cat ~/.ssh/id_ed25519.pub >>~/.ssh/authorized_keys
# sshd ignores authorized_keys when others may write to the home directory.
chmod go-w ~
sudo systemctl start ssh
ssh-keyscan -H "$address" >>~/.ssh/known_hosts 2>/dev/null
ssh -o BatchMode=yes "$USER@$address" 'sudo -n true' || fail "cannot SSH to $USER@$address"

# With rp_filter at 1, or Docker's FORWARD policy of DROP, machines reach nothing outside and nothing says so.
echo 'net.ipv4.conf.all.rp_filter = 2' | sudo tee /etc/sysctl.d/99-virtax-rp-filter.conf >/dev/null
sudo sysctl -qp /etc/sysctl.d/99-virtax-rp-filter.conf
sudo iptables -I FORWARD -s 10.64.0.0/10 -j ACCEPT
sudo iptables -I FORWARD -d 10.64.0.0/10 -m conntrack --ctstate RELATED,ESTABLISHED -j ACCEPT

pool_file="/var/lib/virtax/pool.img"
if [ "$DM_FLAKEY_POOL" = "1" ]; then
    sudo apt-get update -qq
    sudo apt-get install -y -qq dmsetup psmisc "linux-modules-extra-$(uname -r)" || true
    sudo modprobe dm_flakey || fail "dm_flakey kernel module is unavailable on $(uname -r)"
    sudo mkdir -p /var/lib/virtax /var/lib/virtax/pool-mnt
    if ! sudo dmsetup info virtax-pool >/dev/null 2>&1; then
        sudo truncate -s "$POOL_SIZE" /var/lib/virtax/pool-backing.img
        loop_dev=$(sudo losetup --find --show /var/lib/virtax/pool-backing.img)
        sectors=$(sudo blockdev --getsz "$loop_dev")
        sudo dmsetup create virtax-pool --table "0 $sectors flakey $loop_dev 0 1 0"
        sudo mkfs.ext4 -q -F -O ^has_journal /dev/mapper/virtax-pool
    fi
    if ! mountpoint -q /var/lib/virtax/pool-mnt; then
        sudo mount -o errors=continue,sync /dev/mapper/virtax-pool /var/lib/virtax/pool-mnt
    fi
    pool_file="/var/lib/virtax/pool-mnt/pool.img"
fi

raise_after_line=""
if [ "$(printf '%s\n' 0.1.22 "$VERSION" | sort -V | head -n 1)" = 0.1.22 ]; then
    raise_after_line="raise_after = 0"
fi

cat >cluster.toml <<TOML
[release]
url = "$releases"
version = "$VERSION"

[cluster]
ssh = "$USER@$address"
at = "$address"
name_servers = ["1.1.1.1", "8.8.8.8"]
$raise_after_line

[[cluster.ranges]]
name = "ports"
use = "ports"
blocks = ["$address/32"]
only = [{ from = 30000, to = 32767 }]

[[cluster.ranges]]
name = "hosts"
use = "hosts"
blocks = ["$address/32"]

[cluster.worker]
outside = "$card"

[[control]]
name = "ctl-0"

[[worker]]
name = "worker-0"

[worker.storage.pools.local]
file = "$pool_file"
size = "$POOL_SIZE"

[[ingress]]
name = "ingress-0"
addresses = ["$address"]
TOML

unset XDG_RUNTIME_DIR
bin/virtax-install up cluster.toml

if [ "$DM_FLAKEY_POOL" = "1" ]; then
    sudo mkdir -p /etc/systemd/system/virtax-storage.service.d /etc/systemd/system/virtax-worker.service.d
    printf '[Unit]\nStartLimitIntervalSec=0\n' | sudo tee /etc/systemd/system/virtax-storage.service.d/drill.conf >/dev/null
    printf '[Unit]\nStartLimitIntervalSec=0\n' | sudo tee /etc/systemd/system/virtax-worker.service.d/drill.conf >/dev/null
    sudo systemctl daemon-reload
fi

cat >"$dir/env" <<ENV
export VIRTAX_API=$address
export VIRTAX_API_KEY="\$(cat "$dir/.virtax-state/api-key")"
export VIRTAX_VERSION=$VERSION
export PATH="$dir/bin:\$PATH"
ENV
# shellcheck disable=SC1091
source ./env
vx node list
vx cluster version || true
echo "virtax-up: virtax $VERSION is ready. Run: source $dir/env"
