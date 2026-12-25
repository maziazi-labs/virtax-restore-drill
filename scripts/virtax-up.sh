#!/usr/bin/env bash
# Installs a pinned single-node virtax on THIS host. Use a disposable server: virtax has no uninstall.
# Needs x86-64, /dev/kvm, kernel 6.17 or later, and sudo without a password.
#
#   scripts/virtax-up.sh && source .virtax/env
set -euo pipefail

VERSION=${VIRTAX_VERSION:-0.1.20}
POOL_SIZE=${POOL_SIZE:-64GiB}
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

cat >cluster.toml <<TOML
[release]
url = "$releases"
version = "$VERSION"

[cluster]
ssh = "$USER@$address"
at = "$address"
name_servers = ["1.1.1.1", "8.8.8.8"]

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
file = "/var/lib/virtax/pool.img"
size = "$POOL_SIZE"

[[ingress]]
name = "ingress-0"
addresses = ["$address"]
TOML

bin/virtax-install up cluster.toml

cat >"$dir/env" <<ENV
export VIRTAX_API=$address
export VIRTAX_API_KEY="\$(cat "$dir/.virtax-state/api-key")"
export PATH="$dir/bin:\$PATH"
ENV
# shellcheck disable=SC1091
source ./env
vx node list
echo "virtax-up: virtax $VERSION is ready. Run: source $dir/env"
