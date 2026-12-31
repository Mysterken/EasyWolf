#!/bin/sh
#
# Builds the browser client into crates/wolf-web/pkg/ and, given a WOLF Data
# folder, links it as crates/wolf-web/game/Data with the manifest the page
# fetches it by (game/manifest.json). SoundFonts (one is linked on its own,
# below) and the editor's AutoBackup folders are left out of the manifest.
#
# MIDI music needs a SoundFont, linked as game/soundfont.sf2: the first of
# EASYWOLF_SOUNDFONT, a *.sf2 in the game folder (DATA_DIR/..), one in
# DATA_DIR, then the system SoundFonts the desktop client looks for. Without
# one MIDI is skipped.
#
# With a game it also writes crates/wolf-web/dist/, a folder to serve or
# deploy: index.html with the game's title (from BasicData/Game.dat) in its
# <title>, description, OpenGraph, Twitter Card and Schema.org tags, so that
# link previews (Discord, Telegram, X, Facebook) and search crawlers, which
# do not run the page's script, show the game; the rest linked from here.
# EASYWOLF_SITE_URL (https://example.com/play) makes the preview image an
# absolute URL, which most scrapers need.
#
# Save files are left out of the folder and of its manifest, and named, unless
# --include-saves (or EASYWOLF_PACK_INCLUDE_SAVES) asks for them; EasyWolf's
# own files and keys always are (tools/release_files.py, which needs python3).
#
# Usage: crates/wolf-web/build.sh [DATA_DIR [--include-saves]]
# Needs the wasm32-unknown-unknown target and wasm-bindgen-cli at the
# version of the wasm-bindgen crate in Cargo.lock.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
target_dir=${CARGO_TARGET_DIR:-$root/target}

# WebAssembly SIMD (simd128), unless the caller set the wasm32 flags itself.
export CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS="${CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS:--C target-feature=+simd128}"
# Keep the target_features custom section so wasm-bindgen detects enabled Wasm features.
CARGO_PROFILE_RELEASE_STRIP=false cargo build --manifest-path "$root/Cargo.toml" -p wolf-web \
    --target wasm32-unknown-unknown --release
wasm-bindgen --target web --no-typescript --out-dir "$here/pkg" \
    "$target_dir/wasm32-unknown-unknown/release/wolf_web.wasm"

# pkg/version.json names this build: the first 16 hex digits of the SHA-256 of
# the wasm module, its JS glue and the page. The page reads it (never cached)
# to load the matching pkg files and to notice when a newer build is served.
hash_stdin() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256
    else
        python3 -c 'import hashlib, sys; print(hashlib.sha256(sys.stdin.buffer.read()).hexdigest())'
    fi
}
version=$(cat "$here/pkg/wolf_web_bg.wasm" "$here/pkg/wolf_web.js" "$here/index.html" \
    | hash_stdin | cut -c1-16)
printf '{"version":"%s"}\n' "$version" > "$here/pkg/version.json"
echo "built $here/pkg (version $version)"

if [ $# -eq 0 ]; then
    exit 0
fi
include_saves=
if [ "${2:-}" = --include-saves ]; then
    include_saves=$2
fi
data=$(cd "$1" && pwd)
mkdir -p "$here/game"
if [ -e "$here/game/Data" ] && [ ! -L "$here/game/Data" ]; then
    echo "$here/game/Data is not a link from an earlier build; move it away first" >&2
    exit 1
fi
rm -f "$here/game/Data"
# A folder holding saves or private files is served through links to the other
# files, so that neither the page nor its manifest has them.
mkdir -p "$target_dir"
served=$(cd "$target_dir" && pwd)/easywolf-web-data
python3 "$root/tools/release_files.py" "$data" "$served" $include_saves
[ -d "$served" ] || served=$data
ln -s "$served" "$here/game/Data"
# The Data-relative paths as JSON strings, sorted, with \ and " escaped.
paths=$(
    cd "$served" && find -L . -type f \
        ! -iname '*.sf2' \
        ! -path '*/AutoBackup*' \
        | sed 's|^\./||' | LC_ALL=C sort \
        | sed -e 's/\\/\\\\/g' -e 's/"/\\"/g' -e 's/.*/"&"/'
)
printf '[%s]\n' "$(printf '%s' "$paths" | paste -sd, -)" > "$here/game/manifest.json"
count=$(printf '%s' "$paths" | grep -c . || true)
# A hash of each listed file's bytes, which the page puts in the file's address:
# a browser keeps the files between visits and never takes an old copy for a new
# one.
python3 - "$served" "$here/game" <<'PY'
import hashlib, json, pathlib, sys

data, game = map(pathlib.Path, sys.argv[1:])
paths = json.loads((game / "manifest.json").read_text(encoding="utf-8"))
versions = {p: hashlib.sha256((data / p).read_bytes()).hexdigest()[:16] for p in paths}
(game / "versions.json").write_text(json.dumps(versions), encoding="utf-8")
PY
echo "linked $data as $here/game/Data; $count files in game/manifest.json"

# The SoundFont for MIDI music, as the desktop client finds it.
soundfont=$(sh "$here/find_soundfont.sh" "$data")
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

# The page for crawlers that do not run scripts: dist/index.html, the page
# with the game's title in its metadata tags (the script rewrites them to the
# same values once it runs).
dist="$here/dist"
mkdir -p "$dist"
for name in sw.js manifest.webmanifest icon-192.png icon-512.png pkg game assets; do
    [ -e "$here/$name" ] || continue
    if [ -e "$dist/$name" ] && [ ! -L "$dist/$name" ]; then
        echo "$dist/$name is not a link from an earlier build; leaving it" >&2
    else
        ln -sfn "$here/$name" "$dist/$name"
    fi
done
title=$(cargo run -q --manifest-path "$root/Cargo.toml" -p wolf-tools \
    --bin game_title -- "$data" 2>/dev/null || true)
if [ -z "$title" ]; then
    cp "$here/index.html" "$dist/index.html"
    echo "no title in $data; wrote $dist/index.html without the game's metadata"
    exit 0
fi
# The title as HTML text, as the text of a JSON string in a <script>, and
# as the replacement of a sed command.
html=$(printf '%s' "$title" | sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g' \
    -e 's/"/\&quot;/g' -e "s/'/\&#39;/g")
json=$(printf '%s' "$title" | sed -e 's/\\/\\\\/g' -e 's/"/\\"/g' -e 's/</\\u003c/g' \
    -e 's/>/\\u003e/g' -e 's/&/\\u0026/g')
sed_text() { printf '%s' "$1" | sed -e 's/[\\&|]/\\&/g'; }
html=$(sed_text "$html")
json=$(sed_text "$json")
description="Play $html online in your browser via EasyWolf"
json_description="Play $json online in your browser via EasyWolf"
image=icon-192.png
site=${EASYWOLF_SITE_URL:-}
if [ -n "$site" ]; then
    image=$(sed_text "${site%/}/icon-192.png")
fi
sed \
    -e "s|<title>EasyWolf</title>|<title>$html</title>|" \
    -e "s|\(<meta name=\"description\" content=\)\"[^\"]*\"|\1\"$description\"|" \
    -e "s|\(<meta property=\"og:title\" content=\)\"[^\"]*\"|\1\"$html\"|" \
    -e "s|\(<meta property=\"og:description\" content=\)\"[^\"]*\"|\1\"$description\"|" \
    -e "s|\(<meta property=\"og:image\" content=\)\"[^\"]*\"|\1\"$image\"|" \
    -e "s|\(<meta name=\"twitter:title\" content=\)\"[^\"]*\"|\1\"$html\"|" \
    -e "s|\(<meta name=\"twitter:description\" content=\)\"[^\"]*\"|\1\"$description\"|" \
    -e "s|\(<meta name=\"twitter:image\" content=\)\"[^\"]*\"|\1\"$image\"|" \
    -e "s|^\( *\"name\": \)\"EasyWolf\",|\1\"$json\",|" \
    -e "s|^\( *\"description\": \)\"Clean-room[^\"]*\",|\1\"$json_description\",|" \
    "$here/index.html" > "$dist/index.html"
printf 'wrote %s for "%s"\n' "$dist/index.html" "$title"
