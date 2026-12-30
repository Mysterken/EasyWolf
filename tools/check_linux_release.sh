#!/usr/bin/env bash
# Checks of the Linux release files, run by .github/workflows/release.yml.
#
#   check_linux_release.sh glibc <version> <program>...
#       Fails if a program or library needs a newer glibc than <version>.
#
#   check_linux_release.sh start <program> [<appimage>]
#       Run as root in a fresh container of the oldest supported Ubuntu. Starts the files under a
#       virtual X screen: the AppImage must start without libxkbcommon-x11 installed, the plain
#       program must name the library there, and must start once the package is installed.
set -euo pipefail

fail() {
    echo "error: $*" >&2
    exit 1
}

check_glibc() {
    local max=$1 file needed
    shift
    for file in "$@"; do
        needed=$(readelf --version-info --wide "$file" | grep -o 'GLIBC_[0-9][0-9.]*' | cut -d_ -f2 | sort -uV | tail -n 1)
        [ -n "$needed" ] || fail "no glibc version found in $file"
        echo "$file needs glibc $needed"
        [ "$(printf '%s\n' "$needed" "$max" | sort -V | tail -n 1)" = "$max" ] ||
            fail "$file needs glibc $needed, newer than $max"
    done
}

# Runs a program in an empty home for some seconds: it must still be running then.
stays_up() {
    local code=0
    xvfb-run -a timeout 15 "$@" >"$log" 2>&1 || code=$?
    cat "$log"
    [ "$code" = 124 ] || fail "$1 ended with code $code"
    ! grep -q panicked "$log" || fail "$1 panicked"
}

check_start() {
    local program appimage=${2:-} code=0
    program=$(readlink -f "$1")
    [ -z "$appimage" ] || appimage=$(readlink -f "$appimage")

    export DEBIAN_FRONTEND=noninteractive
    apt-get update
    # What a basic X11 desktop has and the programs load, with a virtual screen. No xkbcommon.
    apt-get install -y --no-install-recommends xvfb xauth \
        libasound2 libudev1 libfontconfig1 fonts-dejavu-core \
        libx11-6 libx11-xcb1 libxcb1 libxcb-shm0 libxcursor1 libxi6 libxrandr2 libxrender1 \
        libgl1 libegl1 libgl1-mesa-dri
    if ldconfig -p | grep -q libxkbcommon; then
        fail "the container already has libxkbcommon, so this check would prove nothing"
    fi

    log=$(mktemp)
    export HOME
    HOME=$(mktemp -d)
    cd "$HOME"
    chmod +x "$program"

    if [ -n "$appimage" ]; then
        chmod +x "$appimage"
        # A container has no FUSE.
        APPIMAGE_EXTRACT_AND_RUN=1 stays_up "$appimage"
    fi

    xvfb-run -a timeout 15 "$program" >"$log" 2>&1 || code=$?
    cat "$log"
    [ "$code" = 1 ] || fail "without the library the plain program ended with code $code, not 1"
    grep -qF 'libxkbcommon-x11.so.0 could not be loaded' "$log" || fail "the library is not named"
    ! grep -q panicked "$log" || fail "the plain program panicked"

    apt-get install -y --no-install-recommends libxkbcommon-x11-0
    stays_up "$program"
}

command=${1:-}
[ $# -gt 0 ] && shift
case "$command" in
glibc) check_glibc "$@" ;;
start) check_start "$@" ;;
*) fail "usage: check_linux_release.sh glibc|start ..." ;;
esac
