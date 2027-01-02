#!/usr/bin/env bash
# One command on an empty server: build drill, install virtax, and demonstrate restore verification.
# On virtax 0.1.20 (default), shows #2058 (`capture capture plug` dead-point) in three replays.
# On virtax >= 0.1.22 (e.g. VIRTAX_VERSION=0.1.30), verifies #2058 regression, SQLite WAL + COW
# isolation, and snapshot-chain GC.
# Installs virtax on THIS host: use a disposable server, virtax has no uninstall.
#
#   scripts/demo.sh
set -euo pipefail

cd "$(dirname "$0")/.."
fail() { echo "demo: $*" >&2; exit 1; }

[ "$(uname -s)" = Linux ] || fail "needs Linux, this is $(uname -s)"
[ -e /dev/kvm ] || fail "needs KVM: /dev/kvm is missing"
command -v jq >/dev/null || fail "needs jq"
sudo -n true 2>/dev/null || fail "needs sudo without a password"
command -v cargo >/dev/null || fail "needs Rust: cargo is not found"

VERSION=${VIRTAX_VERSION:-0.1.20}
cargo build --release --locked
scripts/virtax-up.sh
# shellcheck source=/dev/null
source .virtax/env

if [ "$(printf '%s\n' 0.1.22 "$VERSION" | sort -V | head -n 1)" = 0.1.22 ]; then
    echo "demo: verifying virtax $VERSION (#2058 regression, SQLite WAL + COW, snapshot GC)"
    ./target/release/drill replay --disposable --times 1 capture capture plug
    ./target/release/drill replay --disposable --times 1 --workload sqlite --check-cow write write capture
    ./target/release/drill replay --disposable --times 1 --check-gc write capture write capture
    echo "demo: virtax $VERSION passed #2058 regression, SQLite WAL + COW, and snapshot GC"
    exit 0
fi

status=0
./target/release/drill replay --disposable --times 3 capture capture plug || status=$?
if [ "$status" -ne 0 ] && [ "$status" -ne 1 ] && [ "$status" -ne 3 ]; then
    exit "$status"
fi

if jq -e 'any(.[]; any(.findings[]; .kind == "dead-point" and (.reason | test("the state has [0-9]+ devices where the machine has [0-9]+"))))' results/replay.json >/dev/null; then
    echo "demo: #2058 shown: a ready point that no machine starts from"
    exit 0
fi
fail "no dead-point with 'the state has N devices where the machine has M' in results/replay.json"
