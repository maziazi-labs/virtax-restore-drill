#!/usr/bin/env bash
# Asks a real virtax cluster the questions that other code depends on. Every question gets its own file under
# results/samples/. A failed command is recorded and the probe goes on: a refusal is an answer too.
#
#   source .virtax/env
#   scripts/probe.sh
#
# Needs vx, jq, VIRTAX_API and VIRTAX_API_KEY.
set -uo pipefail

out_dir=${OUT:-results/samples}
mkdir -p "$out_dir"
out=$(cd "$out_dir" && pwd)
cd "$(dirname "$0")" || exit
# shellcheck source=scripts/lib.sh
source ./lib.sh

tag=probe-$$
work=$(mktemp -d)
SETTLE=${SETTLE:-5}
machine=''
disk_image=''
boot=''
extra=''
net=''
isolated=''
fork=''
fork_boot=''
fail_boot=''
fail_machine=''
called_boot=''
called_machine=''
big_text=''
big_json=''
point_ids=''

tidy() {
    for name in "$fork" "$fail_machine" "$called_machine" "$machine" "$big_text" "$big_json"; do
        [ -z "$name" ] || drop_machine "$name"
    done
    for disk in "$extra" "$boot" "$disk_image" "$fork_boot" "$fail_boot" "$called_boot"; do
        [ -z "$disk" ] || vx disk remove "$disk" >/dev/null 2>&1 || true
    done
    for network in "$net" "$isolated"; do
        [ -z "$network" ] || vx network remove "$network" >/dev/null 2>&1 || true
    done
    for point in $point_ids; do
        [ -z "$point" ] || vx point remove "$point" >/dev/null 2>&1 || true
    done
    rm -rf "${work:?}"
}
trap tidy EXIT

# Removes the API address, the key and this host's name. This repository is public.
redact() {
    jq --arg key "${VIRTAX_API_KEY:-}" --arg api "${VIRTAX_API:-}" --arg host "$(hostname 2>/dev/null || true)" '
        def clean: if type == "string" then
            (if $key != "" then split($key) | join("API_KEY") else . end)
            | (if $api != "" then split($api) | join("API_ADDRESS") else . end)
            | gsub("[0-9]{1,3}(\\.[0-9]{1,3}){3}"; "ADDRESS")
            | (if $host != "" then split($host) | join("HOST") else . end)
        else . end;
        walk(clean)'
}

# run_to RUNS_FILE DESCRIPTION COMMAND...
# Records one command as a JSON object: description, command, exit, stdout and stderr.
run_to() {
    local runs_file=$1 description=$2
    shift 2
    local stdout_file stderr_file status=0
    stdout_file=$(mktemp "$work/stdout.XXXXXX")
    stderr_file=$(mktemp "$work/stderr.XXXXXX")
    timeout "${LIMIT:-60}" "$@" >"$stdout_file" 2>"$stderr_file" || status=$?
    jq -nc --arg description "$description" --arg command "$*" --argjson exit "$status" \
        --rawfile stdout "$stdout_file" --rawfile stderr "$stderr_file" \
        '{description: $description, command: $command, exit: $exit, stdout: $stdout, stderr: $stderr}' \
        >>"$runs_file"
    rm -f "$stdout_file" "$stderr_file"
    say "probe: $description -> exit $status"
}

sample_name=''
sample_title=''
sample_runs=''
start_sample() { # FILE QUESTION
    sample_name=$1
    sample_title=$2
    sample_runs=$(mktemp "$work/runs.XXXXXX")
}
end_sample() {
    jq -s --arg question "$sample_title" '{question: $question, runs: .}' "$sample_runs" | redact >"$out/$sample_name"
    rm -f "$sample_runs"
}
one_sample() { # FILE QUESTION COMMAND...
    local file=$1 question=$2
    shift 2
    start_sample "$file" "$question"
    run_to "$sample_runs" "$*" "$@"
    end_sample
}

say "probe: starting"

# 1. Lists -----------------------------------------------------------------------------------------------------

net=$(vx network create --name "$tag-net" --json 2>/dev/null | id)
isolated=$(vx network create --name "$tag-isolated" --json 2>/dev/null | id)
disk_image=$(vx disk from-image "$IMAGE" --name "$tag-image" --json 2>/dev/null | id)
if [ -n "$disk_image" ]; then ready disk "$disk_image"; fi
boot=$(vx disk copy "$disk_image" --name "$tag-boot" --json 2>/dev/null | id)
if [ -n "$boot" ]; then ready disk "$boot"; fi
extra=$(vx disk create 64M --name "$tag-extra" --json 2>/dev/null | id)
if [ -n "$extra" ]; then ready disk "$extra"; fi
machine=$(timeout 120 vx machine create "$boot" --name "$tag" --net "eth0=$net" --memory 512M --wait --json -- sleep 999999 2>/dev/null | id)
if [ -n "$machine" ]; then
    inside "$machine" sh -c "echo $tag >/proof && sync" >/dev/null 2>&1 || true
fi
# A capture right after a start can be refused (#2008).
sleep "$SETTLE"

ready_point=$(timeout 60 vx machine capture "$machine" --name "$tag-ready" --json 2>/dev/null | id)
if [ -n "$ready_point" ]; then
    point_ids="$point_ids $ready_point"
    timeout 120 vx point wait "$ready_point" >/dev/null 2>&1 || true
fi

# 2. What vx prints when VIRTAX_API cannot be reached ---------------------------------------------------------

start_sample api-unreachable.json "What vx prints when VIRTAX_API cannot be reached"
run_to "$sample_runs" "vx node list with a VIRTAX_API that cannot be looked up in DNS" \
    env VIRTAX_API=unreachable.invalid vx node list
run_to "$sample_runs" "vx node list --json with a VIRTAX_API that cannot be looked up in DNS" \
    env VIRTAX_API=unreachable.invalid vx node list --json
run_to "$sample_runs" "vx node list with a VIRTAX_API that refuses the connection" \
    env VIRTAX_API=127.0.0.1 vx node list
run_to "$sample_runs" "vx node list --json with a VIRTAX_API that refuses the connection" \
    env VIRTAX_API=127.0.0.1 vx node list --json
end_sample

# 3. A machine larger than the worker -------------------------------------------------------------------------

start_sample machine-too-large.json "What vx prints when a machine is asked for that is larger than the worker"
run_to "$sample_runs" "vx machine create --memory 1T (text)" \
    vx machine create "$disk_image" --name "$tag-big-text" --net "eth0=$net" --memory 1T -- sleep 999999
big_text=$(tail -n 1 "$sample_runs" | jq -r '.stdout // empty' 2>/dev/null | id) || big_text=''
run_to "$sample_runs" "vx machine create --memory 1T --json" \
    vx machine create "$disk_image" --name "$tag-big-json" --net "eth0=$net" --memory 1T --json -- sleep 999999
big_json=$(tail -n 1 "$sample_runs" | jq -r '.stdout // empty' 2>/dev/null | id) || big_json=''
end_sample

# 4. A fork that does not start, with the sequence of scripts/dead-point.sh -----------------------------------

first=$(timeout 60 vx machine capture "$machine" --name "$tag-first" --json 2>/dev/null | id)
second=$(timeout 60 vx machine capture "$machine" --name "$tag-second" --json 2>/dev/null | id)
if [ -n "$first" ]; then point_ids="$point_ids $first"; fi
if [ -n "$second" ]; then point_ids="$point_ids $second"; fi
vx machine plug "$machine" block extra "$extra" >/dev/null 2>&1 || true
if [ -n "$second" ]; then
    timeout 120 vx point wait "$second" >/dev/null 2>&1 || true
    fork_boot=$(copy_boot_of "$second" "$tag-forkboot" 2>/dev/null) || fork_boot=''
    if [ -n "$fork_boot" ]; then
        fork=$(timeout 60 vx machine create "$fork_boot" --point "$second" --name "$tag-fork" \
            --label drill=fork --net "eth0=$isolated" --egress eth0=none --json 2>/dev/null | id)
    fi
fi
if [ -n "$fork" ]; then
    for ((n = 1; n <= 40; n++)); do
        seen=$(vx machine get "$fork" --json 2>/dev/null) || seen='{}'
        phase=$(jq -r '.phase // empty' <<<"$seen" 2>/dev/null) || phase=''
        waiting=$(jq -r '.waiting // empty' <<<"$seen" 2>/dev/null) || waiting=''
        if [ "$phase" = running ] || [ -n "$waiting" ]; then break; fi
        sleep 1
    done
    sleep 2
fi

# 5. The four list commands ----------------------------------------------------------------------------------

one_sample machine-list.json "vx machine list --json" vx machine list --json
one_sample disk-list.json "vx disk list --json" vx disk list --json
one_sample point-list.json "vx point list --json" vx point list --json
one_sample network-list.json "vx network list --json" vx network list --json

# 6. vx machine get --json of the fork that does not start ----------------------------------------------------

one_sample dead-fork.json "vx machine get --json of a fork that does not start, made with the sequence of scripts/dead-point.sh" \
    vx machine get "$fork" --json

if [ -n "$fork" ]; then drop_machine "$fork"; fork=''; fi
if [ -n "$fork_boot" ]; then vx disk remove "$fork_boot" >/dev/null 2>&1 || true; fork_boot=''; fi
vx machine unplug "$machine" extra >/dev/null 2>&1 || true
for point in $point_ids; do vx point remove "$point" >/dev/null 2>&1 || true; done
point_ids=''
sleep "$SETTLE"

# 7. vx point get --json of a point that is ready -----------------------------------------------------------

ready_point=$(timeout 60 vx machine capture "$machine" --name "$tag-ready-again" --json 2>/dev/null | id)
if [ -n "$ready_point" ]; then
    point_ids="$point_ids $ready_point"
    timeout 120 vx point wait "$ready_point" >/dev/null 2>&1 || true
fi
one_sample point-ready.json "vx point get --json of a point that is ready" \
    vx point get "$ready_point" --json

# 8. Inside a machine: tmpfs, sync /proof, drop_caches, and /witness in the next exec --------------------------

start_sample tmpfs.json "In a machine: mount -t tmpfs, and whether /witness is still a tmpfs in the next vx machine exec"
run_to "$sample_runs" "vx machine exec: mkdir -p /witness && mount -t tmpfs tmpfs /witness && grep ' /witness ' /proc/mounts" \
    vx machine exec --no-terminal "$machine" -- sh -c 'mkdir -p /witness && mount -t tmpfs tmpfs /witness && grep " /witness " /proc/mounts'
run_to "$sample_runs" "next vx machine exec: grep ' /witness ' /proc/mounts" \
    vx machine exec --no-terminal "$machine" -- sh -c 'grep " /witness " /proc/mounts'
run_to "$sample_runs" "next vx machine exec: grep ' /dev/shm ' /proc/mounts" \
    vx machine exec --no-terminal "$machine" -- sh -c 'grep " /dev/shm " /proc/mounts'
end_sample

one_sample sync-proof.json "In a machine: sync /proof" \
    vx machine exec --no-terminal "$machine" -- sh -c 'sync /proof'

one_sample drop-caches.json "In a machine: a write to /proc/sys/vm/drop_caches" \
    vx machine exec --no-terminal "$machine" -- sh -c 'echo 3 >/proc/sys/vm/drop_caches'

# 9. A capture right after a wake, 5 times --------------------------------------------------------------------

start_sample capture-after-wake.json "A capture right after a wake, 5 times: is it refused, as in issue 2008 of virtax?"
for ((n = 1; n <= 5; n++)); do
    run_to "$sample_runs" "try $n: vx machine hibernate $machine --wait" vx machine hibernate "$machine" --wait
    run_to "$sample_runs" "try $n: vx machine wake $machine --wait" vx machine wake "$machine" --wait
    run_to "$sample_runs" "try $n: vx machine capture $machine --name $tag-wake-$n --json" \
        vx machine capture "$machine" --name "$tag-wake-$n" --json
    last_stdout=$(tail -n 1 "$sample_runs" | jq -r '.stdout // empty' 2>/dev/null) || last_stdout=''
    wake_point=$(jq -r '.id // empty' <<<"$last_stdout" 2>/dev/null) || wake_point=''
    if [ -n "$wake_point" ]; then
        point_ids="$point_ids $wake_point"
        timeout 120 vx point wait "$wake_point" >/dev/null 2>&1 || true
    fi
done
end_sample

# 10. vx point get --json of a point that is failed, if there is one -------------------------------------------

failed_point=''
for point in $point_ids; do
    seen=$(vx point get "$point" --json 2>/dev/null) || seen='{}'
    if [ -n "$(jq -r '.failed // empty' <<<"$seen" 2>/dev/null)" ]; then
        failed_point=$point
        break
    fi
done

# A point fails when its machine stops before its state is kept. Try once to make one, and a machine waiting on it
# gets its start called off when the point fails.
called_off=''
if [ -z "$failed_point" ]; then
    fail_boot=$(vx disk copy "$disk_image" --name "$tag-fail-boot" --json 2>/dev/null | id)
    called_boot=$(vx disk copy "$disk_image" --name "$tag-called-boot" --json 2>/dev/null | id)
    if [ -n "$fail_boot" ]; then
        ready disk "$fail_boot" || true
        fail_machine=$(timeout 120 vx machine create "$fail_boot" --name "$tag-fail" --net "eth0=$net" --memory 2G --wait --json -- sleep 999999 2>/dev/null | id)
    fi
    if [ -n "$called_boot" ]; then
        ready disk "$called_boot" || true
    fi
fi
if [ -z "$failed_point" ] && [ -n "$fail_machine" ]; then
    inside "$fail_machine" sh -c "echo 0 >/proof" >/dev/null 2>&1 || true
    sleep 2
    fail_point=$(timeout 60 vx machine capture "$fail_machine" --name "$tag-fail-point" --json 2>/dev/null | id)
    if [ -n "$fail_point" ] && [ -n "$called_boot" ]; then
        called_machine=$(timeout 60 vx machine create "$called_boot" --point "$fail_point" --name "$tag-called" \
            --net "eth0=$net" --json 2>/dev/null | id)
    fi
    timeout 60 vx machine stop "$fail_machine" --force --wait >/dev/null 2>&1 || true
    timeout 60 vx machine remove "$fail_machine" --disks all >/dev/null 2>&1 || true
    fail_machine=''
    if [ -n "$fail_point" ]; then
        point_ids="$point_ids $fail_point"
        for ((n = 1; n <= 30; n++)); do
            seen=$(vx point get "$fail_point" --json 2>/dev/null) || seen='{}'
            if [ -n "$(jq -r '.failed // empty' <<<"$seen" 2>/dev/null)" ]; then
                failed_point=$fail_point
                break
            fi
            if [ "$(jq -r '.ready // false' <<<"$seen" 2>/dev/null)" = true ]; then break; fi
            sleep 1
        done
    fi
    if [ -n "$called_machine" ]; then
        for ((n = 1; n <= 30; n++)); do
            seen=$(vx machine get "$called_machine" --json 2>/dev/null) || seen='{}'
            if [ "$(jq -r '.calledOff != null // false' <<<"$seen" 2>/dev/null)" = true ]; then
                called_off=yes
                break
            fi
            sleep 1
        done
    fi
fi
if [ -n "$fail_boot" ]; then
    vx disk remove "$fail_boot" >/dev/null 2>&1 || true
    fail_boot=''
fi

if [ -n "$failed_point" ]; then
    one_sample point-failed.json "vx point get --json of a point that is failed" \
        vx point get "$failed_point" --json
else
    jq -n '{
        question: "vx point get --json of a point that is failed, if there is one",
        found: false,
        reason: "No point became failed on this fresh cluster; every point stayed ready."
    }' | redact >"$out/point-failed.json"
fi
if [ "$called_off" = yes ]; then
    one_sample called-off-start.json "vx machine get --json of a machine whose start was called off (field calledOff)" \
        vx machine get "$called_machine" --json
fi

say "probe: finished"
