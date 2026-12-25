#!/usr/bin/env bash
# Reproduces boxd-sh/virtax#2058: a point that is `ready` and that no machine can start from.
# The sequence is the reporter's: capture a running machine twice, then plug a disk into it.
#
#   scripts/dead-point.sh at-once    plug right after the captures: the second point should be dead
#   scripts/dead-point.sh control    plug 5 s later: both points should work
#
# Every try starts three machines side by side:
#   first, second  from each point, with its memory (warm)
#   cold           on a copy of the second point's boot disk, without the point
#
# Exit 0: the arm behaved as described. Exit 1: it did not, or a try could not be judged.
set -euo pipefail

arm=${1:-}
case $arm in
at-once) delay=0 ;;
control) delay=5 ;;
*) echo "usage: $0 at-once|control" >&2; exit 2 ;;
esac
TRIES=${TRIES:-3}
[[ $TRIES =~ ^[1-9][0-9]?$ ]] || { echo "TRIES must be 1 to 99, not '$TRIES'" >&2; exit 2; }
DEADLINE=${DEADLINE:-40} # seconds a machine has to run; the reporter used 40
SETTLE=${SETTLE:-5}
mkdir -p "${OUT:-results}"
out=$(cd "${OUT:-results}" && pwd)

cd "$(dirname "$0")"
# shellcheck source=scripts/lib.sh
source ./lib.sh

tag=dead-point-$$
work=$(mktemp -d)
log=$out/$arm.jsonl
: >"$log"
machine='' extra='' image='' net='' isolated=''
tidy() {
    [ -z "$machine" ] || drop_machine "$machine"
    [ -z "$extra" ] || vx disk remove "$extra" >/dev/null 2>&1 || true
    [ -z "$image" ] || vx disk remove "$image" >/dev/null 2>&1 || true
    for network in $net $isolated; do vx network remove "$network" >/dev/null 2>&1 || true; done
    rm -rf "${work:?}"
}
trap tidy EXIT

verdict() { jq -nc --arg verdict "$1" --arg reason "${2:-}" '{verdict: $verdict, reason: $reason}'; }

observe() { # MACHINE: RUNS only if it is running and has the source's file
    local end=$((SECONDS + DEADLINE)) seen why
    while :; do
        seen=$(vx machine get "$1" --json 2>/dev/null) || seen='{}'
        if [ "$(jq -r .phase <<<"$seen")" = running ] && [ "$(inside "$1" cat /proof 2>/dev/null || true)" = "$tag" ]; then
            verdict RUNS
            return
        fi
        [ "$SECONDS" -lt "$end" ] || break
        sleep 1
    done
    why=$(jq -r '"\(.phase): \(.waiting // "no reason given" | tostring)"' <<<"$seen")
    # Only this refusal is #2058. A machine that waits for room, say, is not.
    if [[ $why =~ the\ state\ has\ [0-9]+\ devices\ where\ the\ machine\ has\ [0-9]+ ]]; then
        verdict DEAD "$why"
    else
        verdict UNCLEAR "$why"
    fi
}

try_point() { # NAME POINT warm|cold: writes $round/NAME.json
    local copy made said=$round/$1.err
    if ! ready point "$2" 2>"$said"; then
        verdict UNCLEAR "the point did not become ready: $(cat "$said")" >"$round/$1.json"
        return
    fi
    if ! copy=$(copy_boot_of "$2" "$tag-$1" 2>"$said"); then
        verdict UNCLEAR "its boot disk could not be copied: $(cat "$said")" >"$round/$1.json"
        return
    fi
    local words=(machine create "$copy" --name "$tag-$1" --label drill=fork --net "eth0=$isolated" --egress eth0=none --json)
    if [ "$3" = warm ]; then words+=(--point "$2"); else words+=(--memory 512M -- sleep 999999); fi
    if ! made=$(vx "${words[@]}" 2>"$said" | id); then
        verdict UNCLEAR "the machine was not made: $(cat "$said")" >"$round/$1.json"
        vx disk remove "$copy" >/dev/null 2>&1 || true
        return
    fi
    observe "$made" >"$round/$1.json"
    drop_machine "$made"
}

capture() { vx machine capture "$machine" --name "$tag-$1" --json | id; }

net=$(vx network create --name "$tag-net" --json | id)
isolated=$(vx network create --name "$tag-isolated" --json | id)
image=$(vx disk from-image "$IMAGE" --name "$tag-image" --json | id)
ready disk "$image"
boot=$(vx disk copy "$image" --name "$tag-boot" --json | id)
ready disk "$boot"
extra=$(vx disk create 64M --name "$tag-extra" --json | id)
ready disk "$extra"
machine=$(vx machine create "$boot" --name "$tag" --net "eth0=$net" --memory 512M --wait --json -- sleep 999999 | id)
inside "$machine" sh -c "echo $tag >/proof && sync"
# A capture right after a start can be refused (#2008).
sleep "$SETTLE"

for ((n = 1; n <= TRIES; n++)); do
    round=$work/$n
    mkdir "$round"
    first=$(capture first)
    second=$(capture second)
    sleep "$delay"
    vx machine plug "$machine" block extra "$extra" >/dev/null

    try_point first "$first" warm &
    try_point second "$second" warm &
    try_point cold "$second" cold &
    wait

    jq -nc --argjson try "$n" --arg arm "$arm" \
        --slurpfile first "$round/first.json" --slurpfile second "$round/second.json" --slurpfile cold "$round/cold.json" \
        '{try: $try, arm: $arm, first: $first[0], second: $second[0], cold: $cold[0]}' | tee -a "$log"

    vx machine unplug "$machine" extra >/dev/null
    vx point remove "$first" >/dev/null 2>&1 || say "left behind: point $first"
    vx point remove "$second" >/dev/null 2>&1 || say "left behind: point $second"
    sleep "$SETTLE"
done

./judge.sh "$arm" "$TRIES" "$log"
