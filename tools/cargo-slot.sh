#!/usr/bin/env bash
# Runs a heavy command (cargo build, clippy, test) once a machine-wide slot is free, so several
# agents and worktrees share the CPU and the RAM instead of each starting 16 rustc processes.
#
#   tools/cargo-slot.sh cargo nextest run -p wolf-core
#
# EASYWOLF_SLOTS  commands allowed to run at once on this machine (default 2)
# EASYWOLF_JOBS   CARGO_BUILD_JOBS of each command (default 4); the product is the worst-case
#                 number of rustc processes, so keep SLOTS x JOBS near the core count / 2.
# Slots are flock(1) locks: the kernel frees one when its command exits, even after a crash or kill.
set -euo pipefail

slots="${EASYWOLF_SLOTS:-2}"
jobs="${EASYWOLF_JOBS:-4}"
dir="${XDG_RUNTIME_DIR:-/tmp}/easywolf-cargo-slots-$(id -u)"
mkdir -p "$dir"

[ "$#" -gt 0 ] || { echo "usage: $0 COMMAND [ARGS...]" >&2; exit 2; }

waited=0
while true; do
    for ((i = 0; i < slots; i++)); do
        exec {fd}>"$dir/slot$i"
        if flock -n "$fd"; then
            [ "$waited" -eq 0 ] || echo "cargo-slot: slot $i free after ${waited}s" >&2
            export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-$jobs}"
            # The command is a child, not an exec: this shell keeps the descriptor (and the lock).
            status=0
            nice -n 10 "$@" || status=$?
            exit "$status"
        fi
        exec {fd}>&-
    done
    [ "$waited" -ne 0 ] || echo "cargo-slot: all $slots slots busy, waiting" >&2
    sleep 2
    waited=$((waited + 2))
done
