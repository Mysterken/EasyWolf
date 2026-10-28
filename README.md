# EASYWolf

A clean-room, cross-platform Rust implementation of the WOLF RPG Editor runtime
(`Game.exe`). It reads the editor's binary formats (`.dat`, `.mps`, `.project`,
`.wolf` archives) and runs a game's events with the behaviour of the original
player, on desktop, Android and in the browser.

EASYWolf plays your own copy of a game. It ships no game data.

## Workspace

| Crate | Role |
| :--- | :--- |
| `crates/wolf-parsers` | Stateless `binrw` parsers: raw WOLF files into typed Rust structs |
| `crates/wolf-core` | Platform-agnostic event VM, game state, collision and saves |
| `crates/wolf-render` | Software 2D renderer |
| `crates/wolf-host` | The game loop and the traits a platform fills in (files, audio, input) |
| `crates/wolf-desktop` | Windows, Linux and macOS runner (`wgpu`, or `softbuffer` as a fallback) |
| `crates/wolf-web` | Browser client: WebAssembly, WebGL2, HTTP Range streaming, PWA shell |
| `crates/wolf-android` | Android `NativeActivity` runner and game launcher |

## Requirements

- Rust 1.99 or newer (`rust-version` in `Cargo.toml`)
- [`just`](https://github.com/casey/just) for the recipes below
- Linux only: `libasound2-dev` and `pkg-config` (audio)
- Browser client: the `wasm32-unknown-unknown` target and `wasm-bindgen-cli` at
  the version of the `wasm-bindgen` crate in `Cargo.lock`
  (`rustup target add wasm32-unknown-unknown`,
  `cargo install wasm-bindgen-cli --version <that version> --locked`)
- Android: `cargo install cargo-apk --locked`, the Android SDK and NDK
  (`ANDROID_HOME`, `ANDROID_NDK_ROOT`) and the `aarch64-linux-android` target

## Desktop

```sh
cargo build --release -p wolf-desktop
./target/release/wolf-desktop [GAME]
```

`GAME` is a `.zip` archive (read into memory; its saves go to `<name>.saves`
beside it) or a game folder of any shape: the `Data` folder is searched for
below it. Without an argument the data comes from `EASYWOLF_DATA_DIR`, or a
`Data` folder (or `Data.wolf`) beside the executable.

| Variable | Effect |
| :--- | :--- |
| `EASYWOLF_DATA_DIR` | The game to run when no argument is given |
| `EASYWOLF_RENDERER` | `wgpu`, `softbuffer` or `auto` (default: `wgpu`, falling back to `softbuffer`) |
| `EASYWOLF_LOG` / `RUST_LOG` | Prints the engine's log to stderr |
| `EASYWOLF_SOUNDFONT` | The SoundFont MIDI music plays through |

Keys: arrows or WASD move, `Z` / Enter / Space confirm, `X` / Escape cancel.
`F1` opens the engine's diagnostic overlay.

## Browser

```sh
just web-drop          # serve the page with no game: drop a .zip or a game folder on it
just web-serve 8080    # serve the Sample Game from a linked folder
```

The page opens at <http://127.0.0.1:8080/>. Nothing is uploaded: the game is
unpacked in the browser, and saves are kept per game title.

### Streaming test

A game zipped on a server can be played as it downloads: the client reads the
archive by HTTP Range requests and fills in the rest in the background. Try it locally with:

```sh
just web-stream                  # the Sample Game on http://127.0.0.1:8080/index.html?stream=game.zip
just web-stream 9000 mf          # another port and game (sample, mf, v3, mayoroba, or a path)
```

`just web-stream` builds the client, zips the game (`tools/zip_game.py`) and
serves it with `tools/range_server.py`, since Python's own `http.server` does
not answer Range requests. Press `F1` for the download progress. A streamed
game is kept in the browser's cache, so the second visit starts offline.

To host your own copy, serve the files of the web release zip from any static
host that answers `Range` requests (with CORS headers when the game is on
another origin), and open
`index.html?stream=URL-of-game.zip`.

### Install as an app (PWA)

Served over HTTPS (or `localhost`), the page installs as a standalone app: a
service worker (`sw.js`) keeps `index.html`, the WebAssembly module, the
manifest and the icons, so the player opens with no network. Game data is
never held by the service worker; streamed archives and SoundFonts have their
own cache (`easywolf:*`). On iOS use Safari's Share, then Add to Home Screen.

## Android

```sh
just apk sample        # a standalone APK with the Sample Game inside: dist/android/sample.apk
cargo apk build --release -p wolf-android   # the launcher alone: target/release/apk/main.apk
```

The launcher APK lists the games in its app folder. `tools/package_apk.py`
bundles one game into the APK.

## Development

```sh
just check             # fmt, clippy, tests, tool tests, wasm32 check; every gate must pass
just setup-hooks       # commit-msg hook: Conventional Commits, no AI signatures
just --list            # every recipe
```

Reference games live in `.targets/` (git-ignored) and are only needed for the
audit, golden and `just desktop` recipes; `just check` runs without them.

## Releases

Pushing a tag `v*` runs `.github/workflows/release.yml`, which builds the
Linux, Windows and macOS (universal) runners, the web distribution and the
Android APK, and attaches them to a draft GitHub release.
See [RELEASE_NOTES_v0.1.0-alpha.md](RELEASE_NOTES_v0.1.0-alpha.md).
