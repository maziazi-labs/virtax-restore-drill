#!/usr/bin/env bash
# The primitives a restore drill stands on: capture a running machine, start an isolated fork, and clean up.
set -euo pipefail
cd "$(dirname "$0")"
# shellcheck source=scripts/lib.sh
source ./lib.sh

tag=smoke-$$
fail() { say "FAIL: $*"; exit 1; }
outside() { inside "$1" wget -q -T 5 -O /dev/null http://example.com; }

net=$(vx network create --name "$tag-net" --json | id)
isolated=$(vx network create --name "$tag-isolated" --json | id)
boot=$(vx disk from-image "$IMAGE" --name "$tag-boot" --json | id)
ready disk "$boot"
machine=$(vx machine create "$boot" --name "$tag" --label drill=on --net "eth0=$net" --memory 512M --wait --json -- sleep 999999 | id)
inside "$machine" sh -c "echo $tag >/proof && sync"
# Without this the fork's silence would prove nothing.
outside "$machine" || fail "the source cannot reach the outside, so the egress check below would mean nothing"
say "ok: the source runs and reaches the outside"
sleep 3

point=$(vx machine capture "$machine" --name "$tag-point" --json | id)
ready point "$point" || fail "the point did not become ready"
copy=$(copy_boot_of "$point" "$tag-fork")
fork=$(vx machine create "$copy" --point "$point" --name "$tag-fork" --label drill=fork \
    --net "eth0=$isolated" --egress eth0=none --json | id)
timeout 60 vx machine wait "$fork" running >/dev/null || fail "the fork did not run: $(vx machine get "$fork" --json)"
[ "$(inside "$fork" cat /proof)" = "$tag" ] || fail "the fork does not have the source's file"
say "ok: the fork runs with the source's file"
if outside "$fork"; then fail "the fork reached the outside with egress none"; fi
say "ok: the fork reaches nothing outside"
label=$(vx machine get "$fork" --json | jq -r '.labels.drill // "none"')
[ "$label" = fork ] || fail "the fork's drill label is '$label': a scheduler would drill it again"
say "ok: the fork has a label of its own"

drop_machine "$fork"
drop_machine "$machine"
vx point remove "$point" >/dev/null
say "PASS: capture, isolated fork and cleanup"
