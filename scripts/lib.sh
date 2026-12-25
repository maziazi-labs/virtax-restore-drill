# shellcheck shell=bash
# Shared by the scripts that talk to a cluster. Needs vx, jq, and VIRTAX_API with VIRTAX_API_KEY.

IMAGE=${IMAGE:-docker.io/library/busybox:1.37}

say() { echo "$*" >&2; }
id() { jq -er .id; }
# vx waits have no deadline of their own.
ready() { timeout 120 vx "$1" wait "$2" >/dev/null; }
inside() { local machine=$1; shift; timeout 20 vx machine exec --no-terminal "$machine" -- "$@"; }
boot_disk_of() { vx point get "$1" --json | jq -er '.disks[] | select(.name == "boot") | .disk'; }

copy_boot_of() { # POINT NAME
    local source copy
    source=$(boot_disk_of "$1") || return 1
    copy=$(vx disk copy "$source" --name "$2" --json | id) || return 1
    ready disk "$copy" || return 1
    echo "$copy"
}

drop_machine() {
    timeout 60 vx machine stop "$1" --force --wait >/dev/null 2>&1 || true
    timeout 60 vx machine remove "$1" --disks all >/dev/null 2>&1 || say "left behind: machine $1"
}
