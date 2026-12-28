#!/usr/bin/env bash
# One command on an empty server: build drill, install virtax, and show #2058 in three replays.
# Installs virtax on THIS host: use a disposable server, virtax has no uninstall.
#
#   scripts/demo.sh
#
# Exits 0 only when a `dead-point` says `the state has N devices where the machine has M`.
set -euo pipefail

cd "$(dirname "$0")/.."
fail() { echo "demo: $*" >&2; exit 1; }

[ "$(uname -s)" = Linux ] || fail "needs Linux, this is $(uname -s)"
[ -e /dev/kvm ] || fail "needs KVM: /dev/kvm is missing"
command -v jq >/dev/null || fail "needs jq"
sudo -n true 2>/dev/null || fail "needs sudo without a password"
command -v cargo >/dev/null || fail "needs Rust: cargo is not found"

cargo build --release --locked
scripts/virtax-up.sh
# shellcheck source=/dev/null
source .virtax/env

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
