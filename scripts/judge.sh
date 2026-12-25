#!/usr/bin/env bash
# Says whether an arm of dead-point.sh behaved as #2058 describes.   judge.sh ARM TRIES RESULTS.jsonl
set -euo pipefail
arm=$1 tries=$2 log=$3

{
    echo "### #2058, $arm"
    echo
    echo "| Try | First point | Second point | Second point's disk alone | Reason |"
    echo "|---|---|---|---|---|"
    jq -r '"| \(.try) | \(.first.verdict) | \(.second.verdict) | \(.cold.verdict) | \([.first, .second, .cold | .reason | select(. != "")] | unique | join("; ") | gsub("[|\n]"; " ")) |"' "$log"
    echo
} | tee -a "${GITHUB_STEP_SUMMARY:-/dev/null}"

case $arm in
at-once)
    # It is a race, so one dead point is enough. An UNCLEAR anywhere is not evidence.
    # shellcheck disable=SC2016
    rule='length == $tries and all(.[]; .cold.verdict == "RUNS" and ([.first, .second | .verdict] | all(. == "RUNS" or . == "DEAD"))) and any(.[]; .second.verdict == "DEAD")'
    yes="REPRODUCED: a ready point that no machine starts from, though its disk is whole"
    ;;
control)
    # shellcheck disable=SC2016
    rule='length == $tries and all(.[]; [.first, .second, .cold | .verdict] | all(. == "RUNS"))'
    yes="CONTROL HOLDS: with the plug 5 s later, every point works"
    ;;
*) echo "unknown arm: $arm" >&2; exit 2 ;;
esac

if jq -es --argjson tries "$tries" "$rule" "$log" >/dev/null; then
    result=$yes status=0
else
    result="NOT AS DESCRIBED: see the table" status=1
fi
echo "**$result**" | tee -a "${GITHUB_STEP_SUMMARY:-/dev/null}"
exit "$status"
