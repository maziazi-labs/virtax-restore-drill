#!/usr/bin/env bash
# Tests the scripts' verdicts against test/vx. It needs no cluster and says nothing about virtax itself.
set -uo pipefail
cd "$(dirname "$0")/.." || exit
top=$(mktemp -d)
trap 'rm -rf "${top:?}"' EXIT
mkdir "$top/bin"
cp test/vx "$top/bin/vx"
command -v timeout >/dev/null || { printf '#!/bin/sh\nshift\nexec "$@"\n' >"$top/bin/timeout"; chmod +x "$top/bin/timeout"; }
export PATH="$top/bin:$PATH"
unset GITHUB_STEP_SUMMARY

try() { # FAKE EXPECTED_STATUS EXPECTED_TEXT SCRIPT [ARG]
    local dir=$top/$1-${5:-smoke} status=0
    mkdir "$dir"
    FAKE=$1 FAKE_DIR=$dir OUT=$dir/results TRIES=1 DEADLINE=1 SETTLE=0 "$4" ${5:+"$5"} >"$dir/said" 2>&1 || status=$?
    if [ "$status" = "$2" ] && grep -qF -- "$3" "$dir/said"; then
        echo "ok   $1 ${5:-smoke}"
    else
        echo "FAIL $1 ${5:-smoke}: exit $status, expected $2 and \"$3\""
        cat "$dir/said"
        return 1
    fi
}

jobs=()
try dead 0 REPRODUCED scripts/dead-point.sh at-once & jobs+=($!)
try healthy 1 "NOT AS DESCRIBED" scripts/dead-point.sh at-once & jobs+=($!)
try full 1 "no worker has room" scripts/dead-point.sh at-once & jobs+=($!)
try lost-disk 1 "NOT AS DESCRIBED" scripts/dead-point.sh at-once & jobs+=($!)
try healthy 0 "CONTROL HOLDS" scripts/dead-point.sh control & jobs+=($!)
try dead 1 "NOT AS DESCRIBED" scripts/dead-point.sh control & jobs+=($!)
try healthy 0 "PASS" scripts/smoke.sh & jobs+=($!)
try leaky 1 "reached the outside" scripts/smoke.sh & jobs+=($!)

failed=0
for job in "${jobs[@]}"; do wait "$job" || failed=$((failed + 1)); done
echo "$((${#jobs[@]} - failed)) of ${#jobs[@]} passed"
[ "$failed" = 0 ]
