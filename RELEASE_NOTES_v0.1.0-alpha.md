# EasyWolf v0.1.0-alpha

The first public build of EasyWolf, a clean-room Rust implementation of the
WOLF RPG Editor runtime. It plays your own copy of a game; no game data is
included.

## Supported platforms

| Platform | Download | Notes |
| :--- | :--- | :--- |
| Windows x86_64 | `easywolf-v0.1.0-alpha-windows-x86_64.exe` | 64-bit standalone executable (Intel / AMD) |
| Windows x86 | `easywolf-v0.1.0-alpha-windows-x86.exe` | 32-bit standalone executable (legacy Windows 7/8/10) |
| Windows arm64 | `easywolf-v0.1.0-alpha-windows-arm64.exe` | 64-bit ARM standalone executable (Snapdragon / Surface) |
| Linux x86_64 AppImage | `easywolf-v0.1.0-alpha-linux-x86_64.AppImage` | Standalone AppImage for desktop & Steam Deck |
| Linux x86_64 binary | `easywolf-v0.1.0-alpha-linux-x86_64` | Standalone 64-bit ELF executable |
| Linux arm64 binary | `easywolf-v0.1.0-alpha-linux-arm64` | Standalone ARM64 ELF executable (Raspberry Pi, handhelds) |
| macOS (universal) | `easywolf-v0.1.0-alpha-macos.dmg` | Disk image mounting universal binary (Apple Silicon + Intel) |
| macOS (binary) | `easywolf-v0.1.0-alpha-macos-universal` | Standalone universal binary |
| Android | `easywolf-v0.1.0-alpha-android.apk` | Standalone launcher APK (phone, tablet, emulator) |
| iOS | `easywolf-v0.1.0-alpha-web.zip` | No native app: host the web build and use Safari's Add to Home Screen |
| Web | `easywolf-v0.1.0-alpha-web.zip` | WebAssembly, WebGL2, installable PWA that opens offline |

## Verified games

- WOLF RPG Editor Sample Game v3.691
- Woditor v3.733 Sample Game
- A WOLF RPG Editor 3.x game in UTF-8
- A WOLF RPG Editor v2.0x game packed in `.wolf` archives

## Features

- Event VM that follows the original player's behaviour, driven by the
  editor's `.dat`, `.mps` and `.project` files, read from game folders, ZIP
  files and the editor's `.wolf` packages. Games are read in memory only;
  nothing of a game is written back out.
- HTTP Range streaming: a zipped game starts playing as it downloads, and is
  kept in the browser for offline play.
- Audio: MIDI music through a SoundFont, Ogg Vorbis and WAV, mixed together.
- 2D rendering through WebGL2 in the browser and `wgpu` on desktop, with a
  software fallback.
- Native `.sav` round trips: saves written by the engine load back, and the
  original player's saves load.
- Touch gamepad overlay, and native click-move (tap or click a tile to walk
  there).
- Progressive Web App shell: the page, engine and icons are cached by a
  service worker, so an installed copy opens with no network.

## Quickstart

Desktop:

```sh
./wolf-desktop path/to/game.zip       # or a game folder, or no argument with a Data folder beside it
```

Web, from a clone of the repository:

```sh
just web-drop                         # drop a game .zip or folder on http://127.0.0.1:8080/
just web-stream 8080 path/to/Data     # stream a zipped game by byte ranges
```

Android: install the APK and put the game folders in the app's folder; the
launcher lists them.

See the [README](README.md) for building from source and [LEGAL.md](LEGAL.md) for what the player does and does not do.

## Known limits

Games that use the editor's Pro protection are not supported: EasyWolf
stops with a message that says so. A game packaged with a passphrase its creator
chose plays when you give that passphrase (`--game-passphrase <hex>` or
`EASYWOLF_GAME_PASSPHRASE` on the desktop, `game-passphrase.txt` on Android, a prompt
in the browser). See [LEGAL.md](LEGAL.md).

This is an alpha. The four games above are the ones checked against the
original player; others may hit commands or behaviours that are not
implemented yet. Please report them with the game's name and version.
