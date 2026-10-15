#!/bin/sh
# crates/wolf-web/build.sh
#
# Builds the browser client into crates/wolf-web/pkg/ and, given a WOLF Data
# folder, links it as crates/wolf-web/game/Data with the manifest the page
# fetches it by (game/manifest.json). Audio files (the browser client has no
# audio yet) and the editor's AutoBackup folders are left out.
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
        ! -iname '*.ogg' ! -iname '*.mid' ! -iname '*.midi' \
        ! -iname '*.wav' ! -iname '*.mp3' ! -path '*/AutoBackup*' \
        | sed 's|^\./||' | LC_ALL=C sort \
        | sed -e 's/\\/\\\\/g' -e 's/"/\\"/g' -e 's/.*/"&"/'
)
printf '[%s]\n' "$(printf '%s' "$paths" | paste -sd, -)" > "$here/game/manifest.json"
count=$(printf '%s' "$paths" | grep -c . || true)
echo "linked $data as $here/game/Data; $count files in game/manifest.json"
