#!/usr/bin/env bash
# Decides whether #2017 (a `ready` point that lost writes) reproduces with one worker.
# Each try starts a fresh source machine whose writer writes n into block n of /blocks, fsyncs, and only
# then notes n in memory (/witness/value). Five tries kill virtax-storage 5 s after the writer starts and
# capture during the outage; five do not. A fork reads m from its memory, drops caches, and checks
# blocks 1..m on its disk.
#
#   source .virtax/env
#   scripts/lost-write.sh
#
# Needs Linux with KVM, virtax on THIS host (VIRTAX_API is its address), vx, jq, and sudo without a password.
set -euo pipefail

TRIES=${TRIES:-5}
[[ $TRIES =~ ^[1-9][0-9]?$ ]] || { echo "TRIES must be 1 to 99, not '$TRIES'" >&2; exit 2; }
SETTLE=${SETTLE:-5} # seconds between writer start and the kill

fail() { echo "lost-write: $*" >&2; exit 1; }
here=$(cd "$(dirname "$0")" && pwd)
out=${OUT:-$here/../results}
mkdir -p "$out"
out=$(cd "$out" && pwd)
cd "$here"
# shellcheck source=scripts/lib.sh
source ./lib.sh

[ "$(uname -s)" = Linux ] || fail "needs Linux, this is $(uname -s)"
[ -e /dev/kvm ] || fail "needs KVM: /dev/kvm is missing"
command -v vx jq sudo >/dev/null || fail "needs vx, jq and sudo"
sudo -n true || fail "needs sudo without a password"
systemctl is-active --quiet virtax-storage || fail "virtax-storage is not running"
host_ips=$(hostname -I 2>/dev/null || true)
[[ " $host_ips " == *" ${VIRTAX_API:-} "* ]] || fail "VIRTAX_API must be an address of this server, not '${VIRTAX_API:-}'"

work=$(mktemp -d)
tag=lost-write-$$
net='' isolated='' image='' boot='' machine='' point=''
trap tidy EXIT

tidy() {
    [ -z "$machine" ] || drop_machine "$machine"
    [ -z "$point" ] || vx point remove "$point" >/dev/null 2>&1 || true
    [ -z "$boot" ] || vx disk remove "$boot" >/dev/null 2>&1 || true
    [ -z "$image" ] || vx disk remove "$image" >/dev/null 2>&1 || true
    for network in $net $isolated; do vx network remove "$network" >/dev/null 2>&1 || true; done
    rm -rf "${work:?}"
}

verdict() { jq -nc --arg verdict "$1" --arg reason "${2:-}" '{verdict: $verdict, reason: $reason}'; }
record() { # TRY ARM DURING: $round/result.json -> log
    jq -nc --argjson try "$1" --arg arm "$2" --arg during "$3" \
        --slurpfile result "$round/result.json" \
        '{try: $try, arm: $arm, during_outage: ($during == "yes"), result: $result[0]}' | tee -a "$log"
}
wait_storage() {
    local end=$((SECONDS + 120))
    until sudo -n systemctl is-active --quiet virtax-storage && vx node list >/dev/null 2>&1; do
        [ "$SECONDS" -lt "$end" ] || fail "virtax-storage did not come back"
        sleep 1
    done
}

# One 4 KiB block every 10 ms: about 100 numbers per second.
writer=$(cat <<'EOF'
mkdir -p /witness
mount -t tmpfs tmpfs /witness
truncate -s 16M /blocks
n=1
while :; do
    printf '%s\n' "$n" | dd of=/blocks bs=4096 seek=$((n - 1)) conv=notrunc,fsync 2>/dev/null || exit 1
    echo "$n" >>/witness/value
    sleep 0.01
    n=$((n + 1))
done
EOF
)
check=$(cat <<'EOF'
if [ ! -e /witness/value ]; then exit 2; fi
m=$(tail -n 1 /witness/value)
if [ -z "$m" ]; then exit 3; fi
echo 3 >/proc/sys/vm/drop_caches || exit 4
n=1
bad=0
while [ "$n" -le "$m" ]; do
    got=$(dd if=/blocks bs=4096 skip=$((n - 1)) count=1 2>/dev/null | tr -d '\0\n')
    if [ "$got" != "$n" ]; then bad=$((bad + 1)); fi
    n=$((n + 1))
done
echo "$m $bad"
EOF
)

# source_last: last number the writer has noted in memory; also proves it is alive.
source_last() {
    local out end=$((SECONDS + 60))
    while :; do
        if out=$(inside "$machine" sh -c 'if [ -e /witness/value ]; then tail -n 1 /witness/value; fi' 2>/dev/null) &&
            [[ $out =~ ^[1-9][0-9]*$ ]]; then
            echo "$out"
            return 0
        fi
        [ "$SECONDS" -lt "$end" ] || return 1
        sleep 1
    done
}

compare() { # FORK -> "M BAD"
    local out said=$work/compare.err end=$((SECONDS + 40))
    while :; do
        if out=$(timeout 60 vx machine exec --no-terminal "$1" -- sh -c "$check" 2>"$said"); then
            echo "$out"
            return 0
        fi
        [ "$SECONDS" -lt "$end" ] || { say "compare: $(cat "$said")"; return 1; }
        sleep 1
    done
}

try_fork() { # NAME POINT ROUND: writes $round/NAME.json
    local name=$1 point=$2 round=$3 label=${3##*/}
    local said=$round/$1.err copy fork out m bad
    if ! ready point "$point" 2>"$said"; then
        verdict UNCLEAR "the point did not become ready: $(cat "$said")" >"$round/$name.json"
        return
    fi
    if ! copy=$(copy_boot_of "$point" "$tag-$label-$name" 2>"$said"); then
        verdict UNCLEAR "its boot disk could not be copied: $(cat "$said")" >"$round/$name.json"
        return
    fi
    if ! fork=$(timeout 120 vx machine create "$copy" --name "$tag-$label-$name" --label drill=fork \
        --net "eth0=$isolated" --egress eth0=none --point "$point" --wait --json 2>"$said" | id); then
        verdict UNCLEAR "the machine was not made: $(cat "$said")" >"$round/$name.json"
        vx disk remove "$copy" >/dev/null 2>&1 || true
        return
    fi
    if ! out=$(compare "$fork" 2>"$said"); then
        verdict UNCLEAR "the fork could not be read: $(cat "$said")" >"$round/$name.json"
    else
        read -r m bad <<<"$out"
        if [ "$bad" -gt 0 ]; then
            verdict LOST "memory says $m, $bad of 1..$m missing on disk" >"$round/$name.json"
        else
            verdict OK "memory says $m, all of 1..$m on disk" >"$round/$name.json"
        fi
    fi
    drop_machine "$fork"
    vx disk remove "$copy" >/dev/null 2>&1 || true
}

net=$(vx network create --name "$tag-net" --json | id)
isolated=$(vx network create --name "$tag-isolated" --json | id)
image=$(vx disk from-image "$IMAGE" --name "$tag-image" --json | id)
ready disk "$image"

checked=0
for arm in kill control; do
    log=$out/$arm.jsonl
    : >"$log"
    for ((n = 1; n <= TRIES; n++)); do
        round=$work/$arm-$n
        mkdir "$round"
        during=no
        point=''
        said=$round/capture.err
        say "$arm $n/$TRIES"
        boot=$(vx disk copy "$image" --name "$tag-$arm-$n" --json | id)
        ready disk "$boot"
        machine=$(vx machine create "$boot" --name "$tag-$arm-$n" --net "eth0=$net" --memory 512M --wait --json \
            -- sh -c "($writer) >/dev/null 2>&1 & sleep 999999" | id)
        # busybox:1.37 must support dd conv=notrunc,fsync: it rejects unknown conv flags.
        # shellcheck disable=SC2016 # the $(...) runs inside the machine
        if [ "$checked" -eq 0 ]; then
            if ! inside "$machine" sh -c 'printf 1 | dd of=/dd-check bs=4096 seek=0 conv=notrunc,fsync 2>/dev/null &&
                [ "$(dd if=/dd-check bs=4096 count=1 2>/dev/null | tr -d "\0\n")" = 1 ] &&
                printf 2 | dd of=/dd-check bs=4096 seek=0 conv=notrunc,fsync 2>/dev/null &&
                [ "$(dd if=/dd-check bs=4096 count=1 2>/dev/null | tr -d "\0\n")" = 2 ]'; then
                fail "dd with conv=notrunc,fsync does not work in $IMAGE"
            fi
            inside "$machine" rm -f /dd-check
            checked=1
        fi
        before=$(source_last) || { verdict UNCLEAR "the writer did not start" >"$round/result.json"; record "$n" "$arm" "$during"; drop_machine "$machine"; machine=''; vx disk remove "$boot" >/dev/null 2>&1 || true; boot=''; continue; }
        sleep "$SETTLE"
        running=$(source_last) || running=0
        if [ "$running" -le "$before" ]; then
            verdict UNCLEAR "the numbers stopped rising before the capture" >"$round/result.json"
            record "$n" "$arm" "$during"
            drop_machine "$machine"
            machine=''
            vx disk remove "$boot" >/dev/null 2>&1 || true
            boot=''
            continue
        fi
        if [ "$arm" = kill ]; then
            sudo -n systemctl kill -s KILL virtax-storage
        fi
        point=$(timeout 60 vx machine capture "$machine" --name "$tag-$arm-$n-point" --json 2>"$said" | id) || point=''
        if [ "$arm" = kill ] && ! sudo -n systemctl is-active --quiet virtax-storage; then
            during=yes
        fi
        wait_storage
        if [ "$arm" = kill ] && [ "$during" != yes ]; then
            verdict UNCLEAR "virtax-storage restarted before the capture finished" >"$round/result.json"
        elif [ -z "$point" ]; then
            verdict UNCLEAR "the capture failed: $(cat "$said")" >"$round/result.json"
        else
            after=$(source_last) || after=0
            if [ "$after" -le "$running" ]; then
                verdict UNCLEAR "the numbers stopped rising after the capture" >"$round/result.json"
            else
                try_fork fork "$point" "$round"
                cp "$round/fork.json" "$round/result.json"
            fi
        fi
        if [ -n "$point" ]; then
            vx point remove "$point" >/dev/null 2>&1 || say "left behind: point $point"
            point=''
        fi
        record "$n" "$arm" "$during"
        drop_machine "$machine"
        machine=''
        vx disk remove "$boot" >/dev/null 2>&1 || true
        boot=''
    done
done

jq -s --arg arm 'kill' '{arm: $arm, tries: length,
    lost: (map(select(.result.verdict == "LOST")) | length),
    ok: (map(select(.result.verdict == "OK")) | length),
    unclear: (map(select(.result.verdict == "UNCLEAR")) | length),
    during_outage: (map(select(.during_outage)) | length)}' "$out/kill.jsonl" >"$work/kill.json"
jq -s --arg arm 'control' '{arm: $arm, tries: length,
    lost: (map(select(.result.verdict == "LOST")) | length),
    ok: (map(select(.result.verdict == "OK")) | length),
    unclear: (map(select(.result.verdict == "UNCLEAR")) | length)}' "$out/control.jsonl" >"$work/control.json"
jq -s '.' "$work/kill.json" "$work/control.json" | tee "$out/lost-write.json"

kill_lost=$(jq -r '.[0].lost' "$out/lost-write.json")
kill_unclear=$(jq -r '.[0].unclear' "$out/lost-write.json")
control_lost=$(jq -r '.[1].lost' "$out/lost-write.json")
control_unclear=$(jq -r '.[1].unclear' "$out/lost-write.json")
echo "lost-write: $kill_lost of $TRIES forks lost a number with the kill, $control_lost of $TRIES without the kill"
[ "$kill_unclear" -eq 0 ] && [ "$control_unclear" -eq 0 ] && [ "$control_lost" -eq 0 ]
