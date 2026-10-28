#!/bin/sh
# crates/wolf-web/find_soundfont.sh
#
# Prints the SoundFont for MIDI music, as the desktop client finds it: the
# first of EASYWOLF_SOUNDFONT, a *.sf2 in the game folder (DATA_DIR/..), one in
# DATA_DIR, then the system SoundFonts. Prints nothing when there is none.
#
# Usage: crates/wolf-web/find_soundfont.sh DATA_DIR
set -eu

data=$1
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
[ -z "$soundfont" ] || printf '%s\n' "$soundfont"
