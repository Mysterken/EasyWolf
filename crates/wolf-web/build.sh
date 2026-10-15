#!/bin/sh
# crates/wolf-web/build.sh
#
# Builds the browser client into crates/wolf-web/pkg/ and, given a WOLF Data
# folder, links it as crates/wolf-web/game/Data with the manifest the page
# fetches it by (game/manifest.json). Audio the client cannot play (WAV, MP3),
# SoundFonts and the editor's AutoBackup folders are left out of the manifest.
#
# MIDI music needs a SoundFont, linked as game/soundfont.sf2: the first of
# EASYWOLF_SOUNDFONT, a *.sf2 in the game folder (DATA_DIR/..), one in
# DATA_DIR, then the system SoundFonts the desktop client looks for. Without
# one MIDI is skipped.
#
# Usage: crates/wolf-web/build.sh [DATA_DIR]
# Needs the wasm32-unknown-unknown target and wasm-bindgen-cli at the
# version of the wasm-bindgen crate in Cargo.lock.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
target_dir=${CARGO_TARGET_DIR:-$root/target}

cargo build --manifest-path "$root/Cargo.toml" -p wolf-web \
    --target wasm32-unknown-unknown --release
wasm-bindgen --target web --no-typescript --out-dir "$here/pkg" \
    "$target_dir/wasm32-unknown-unknown/release/wolf_web.wasm"
echo "built $here/pkg"

if [ $# -eq 0 ]; then
    exit 0
fi
data=$(cd "$1" && pwd)
mkdir -p "$here/game"
if [ -e "$here/game/Data" ] && [ ! -L "$here/game/Data" ]; then
    echo "$here/game/Data is not a link from an earlier build; move it away first" >&2
    exit 1
fi
rm -f "$here/game/Data"
ln -s "$data" "$here/game/Data"
# The Data-relative paths as JSON strings, sorted, with \ and " escaped.
paths=$(
    cd "$data" && find -L . -type f \
        ! -iname '*.wav' ! -iname '*.mp3' ! -iname '*.sf2' \
        ! -path '*/AutoBackup*' \
        | sed 's|^\./||' | LC_ALL=C sort \
        | sed -e 's/\\/\\\\/g' -e 's/"/\\"/g' -e 's/.*/"&"/'
)
printf '[%s]\n' "$(printf '%s' "$paths" | paste -sd, -)" > "$here/game/manifest.json"
count=$(printf '%s' "$paths" | grep -c . || true)
echo "linked $data as $here/game/Data; $count files in game/manifest.json"

# The SoundFont for MIDI music, as the desktop client finds it.
first_sf2() {
    find "$1" -maxdepth 1 -type f -iname '*.sf2' 2>/dev/null | LC_ALL=C sort | head -n 1
}
soundfont=""
if [ -n "${EASYWOLF_SOUNDFONT:-}" ] && [ -f "$EASYWOLF_SOUNDFONT" ]; then
    soundfont=$EASYWOLF_SOUNDFONT
fi
[ -n "$soundfont" ] || soundfont=$(first_sf2 "$data/..")
[ -n "$soundfont" ] || soundfont=$(first_sf2 "$data")
for system in /usr/share/sounds/sf2/FluidR3_GM.sf2 \
    /usr/share/sounds/sf2/default-GM.sf2 /usr/share/soundfonts/default.sf2; do
    if [ -z "$soundfont" ] && [ -f "$system" ]; then
        soundfont=$system
    fi
done
if [ -e "$here/game/soundfont.sf2" ] && [ ! -L "$here/game/soundfont.sf2" ]; then
    echo "$here/game/soundfont.sf2 is not a link from an earlier build; leaving it" >&2
elif [ -n "$soundfont" ]; then
    ln -sfn "$(cd "$(dirname "$soundfont")" && pwd)/$(basename "$soundfont")" \
        "$here/game/soundfont.sf2"
    echo "linked $soundfont as $here/game/soundfont.sf2 (MIDI music)"
else
    rm -f "$here/game/soundfont.sf2"
    echo "no SoundFont found; MIDI music is skipped (set EASYWOLF_SOUNDFONT)"
fi
