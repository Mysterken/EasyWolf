#!/usr/bin/env bash
# Runs a heavy command (cargo build, clippy, test) once a machine-wide slot is free, so several
# agents and worktrees share the CPU and the RAM instead of each starting 16 rustc processes.
#
#   tools/cargo-slot.sh cargo nextest run -p wolf-core
#
# EASYWOLF_SLOTS  commands allowed to run at once on this machine. Default: one per 3 GB of RAM
#                 and per 4 cores, at least 1. The largest rustc is the Slint UI (wolf-ui, about
#                 2 GB, rebuilt only when a .slint file changes); a rebuild after an edit of the
#                 engine peaks near 0.9 GB. The job count hardly changes the peak (one large
#                 process), so the memory is what bounds the slots.
# EASYWOLF_JOBS   CARGO_BUILD_JOBS of each command (default 4).
# EASYWOLF_SCCACHE  set to 0 to skip sccache. When sccache is installed (and RUSTC_WRAPPER is not set
#                 already) it caches the dependencies' compilation on local disk (SCCACHE_CACHE_SIZE,
#                 default 30G): a cold build of the core crates in a fresh worktree took 4:14 instead
#                 of 5:57, 93 % of the compilations hit. The workspace crates and the Slint UI mostly
#                 miss. Do not export CARGO_TARGET_DIR with a different value per run: sccache hashes
#                 it, and every compilation would miss (pass --target-dir instead).
# Slots are flock(1) locks: the kernel frees one when its command exits, even after a crash or kill.
set -euo pipefail

if [ -z "${EASYWOLF_SLOTS:-}" ]; then
    mem_gb=$(awk '/^MemTotal:/ { print int($2 / 1048576) }' /proc/meminfo 2>/dev/null || echo 4)
    cores=$(nproc 2>/dev/null || echo 4)
    by_mem=$((mem_gb / 3))
    by_cores=$((cores / 4))
    slots=$((by_mem < by_cores ? by_mem : by_cores))
    [ "$slots" -ge 1 ] || slots=1
else
    slots="$EASYWOLF_SLOTS"
fi
jobs="${EASYWOLF_JOBS:-4}"
dir="${XDG_RUNTIME_DIR:-/tmp}/easywolf-cargo-slots-$(id -u)"
mkdir -p "$dir"

[ "$#" -gt 0 ] || { echo "usage: $0 COMMAND [ARGS...]" >&2; exit 2; }

if [ "${EASYWOLF_SCCACHE:-1}" != 0 ] && [ -z "${RUSTC_WRAPPER:-}" ] && command -v sccache >/dev/null 2>&1; then
    export RUSTC_WRAPPER=sccache SCCACHE_CACHE_SIZE="${SCCACHE_CACHE_SIZE:-30G}"
fi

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
