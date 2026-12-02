# CLI Packaging & Runtime Reference

This page lists the switches of the `wolf-desktop` binary, including `--pack`, which packages a game for every platform with nothing else installed (see the [Package Your Game](../tutorials/package_your_game.md) tutorial). It also covers the Python tools in `tools/` that contributors use to build, package, serve and archive games from a source checkout.

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#wolf-desktop-runtime-flags--environment-variables">wolf-desktop Runtime Flags & Environment Variables</a></li>
    <li><a href="#tools-package_desktop-py">tools/package_desktop.py</a></li>
    <li><a href="#tools-package_apk-py">tools/package_apk.py</a></li>
    <li><a href="#tools-zip_game-py">tools/zip_game.py</a></li>
    <li><a href="#tools-build_windows-py">tools/build_windows.py</a></li>
    <li><a href="#tools-range_server-py">tools/range_server.py</a></li>
    <li><a href="#tools-docker_pack-py">tools/docker_pack.py</a></li>
    <li><a href="#tools-build_docs-py">tools/build_docs.py</a></li>
    <li><a href="#tools-serve_docs-py">tools/serve_docs.py</a></li>
    <li><a href="#exit-codes">Exit Codes</a></li>
  </ul>
</details>

---

## `wolf-desktop` Runtime Flags & Environment Variables

### Usage
```bash
wolf-desktop [OPTIONS] [GAME]
```
Where `[GAME]` is an optional path to a game directory, or an archive file (`.zip`, `.7z`, `.rar`, `.wolf`). If omitted, the engine inspects `EASYWOLF_DATA_DIR` or probed local folders.

> [!NOTE]
> Flags such as `--scale`, `--fullscreen`, and `--hud` do not exist on the command line; display scaling and HUD views are controlled via runtime hotkeys (`F4` for window scale, `F11` for fullscreen, `F1`/`F3`/`F8` for Engine HUD, `F7` for Pictures, `F9` for Variables, `F2` for Settings).

<div class="wolf-widget" id="packaging-target-resolver">
<div style="font-weight: 700; font-size: 13.5px; margin-bottom: 8px;">🚀 Interactive Packaging & Deployment Target Resolver</div>
<p style="font-size: 12.5px; color: var(--fg); opacity: 0.85; margin: 0 0 10px 0;">Select your deployment target and toggle CLI arguments, options, or flags to generate and inspect the exact build command in real time:</p>
<div class="widget-submodes">
<button class="widget-submode-btn active" data-target="pack">📦 Repack (--pack)</button>
<button class="widget-submode-btn" data-target="android">📱 Android APK (source)</button>
<button class="widget-submode-btn" data-target="web">🌐 Web WASM / PWA (source)</button>
<button class="widget-submode-btn" data-target="desktop">🖥️ Standalone Desktop (source)</button>
<button class="widget-submode-btn" data-target="ci">🧪 Test Suites & CI</button>
</div>
<div class="hud-card" style="margin-top: 10px;">
<div class="hud-card-title"><span data-role="pkg-title">Repack a Game with the Released Runtimes (Recommended)</span></div>
<div class="hud-metric-row"><span>Dedicated Tool:</span><span class="pkg-tool-badge" data-role="pkg-tool">wolf-desktop --pack</span></div>
<div class="hud-metric-row"><span>System Prerequisites:</span><span data-role="pkg-prereqs">None: the wolf-desktop download only (runtimes are fetched once, checked and cached)</span></div>
<div class="hud-metric-row"><span>Asset Invariants:</span><span class="hud-val-info" data-role="pkg-rules">Repacks easywolf-*.exe / easywolf-linux-* / easywolf-macos-universal.zip / easywolf-android.apk / easywolf-web.zip around the game; APK signed with the creator key or --android-key (ECDSA P-256 PEM).</span></div>
<div class="hud-metric-row"><span>Verification Suite:</span><span data-role="pkg-verify">just t wolf-desktop -E 'test(pack::)'</span></div>
<div style="margin-top: 14px; padding-top: 12px; border-top: 1px solid rgba(255, 255, 255, 0.08);">
<div style="font-size: 12px; font-weight: 700; color: #38bdf8; text-transform: uppercase; letter-spacing: 0.5px; margin-bottom: 10px;">⚙️ Customize Arguments & Flags:</div>
<div data-role="pkg-options" style="display: grid; grid-template-columns: repeat(auto-fit, minmax(200px, 1fr)); gap: 10px; font-size: 12px;"></div>
</div>
<div class="pkg-cmd-terminal" style="margin-top: 14px;">
<div class="pkg-cmd-content">
<span class="pkg-cmd-prompt">$</span>
<span class="pkg-cmd-text" data-role="pkg-cmd">wolf-desktop --pack path/to/MyGame --targets all</span>
</div>
<button class="hud-btn" data-role="pkg-copy" style="white-space: nowrap;">Copy Command</button>
</div>
</div>
</div>

| CLI Flag | Environment Variable | Choices / Values | Default | Description |
| :--- | :--- | :--- | :--- | :--- |
| `[GAME]` | `EASYWOLF_DATA_DIR` | Directory or archive path | Probed local `Data/` | Game source folder or archive. |
| `--present-mode MODE` | `EASYWOLF_PRESENT_MODE` | `auto-vsync`, `fifo`, `fifo-relaxed`<br>`mailbox`, `immediate`, `auto-no-vsync` | `auto-vsync` | Presentation mode on the display surface. |
| `--frame-latency N` | `EASYWOLF_FRAME_LATENCY` | `1`, `2`, `3` | `2` | Swapchain frame queue depth (desired maximum frame latency). |
| `--tick-source SOURCE` | `EASYWOLF_TICK_SOURCE` | `timer`, `vsync` | `timer` | Fixed 60 Hz monotonic clock (`timer`) vs refresh-locked presentation (`vsync`). |
| `--timer MODE` | `EASYWOLF_TIMER` | `default`, `precise` | `default` | Standard OS timer vs 1 ms precision timer with spin wait. |
| `--spin-ms N` | `EASYWOLF_SPIN_MS` | `0..16` | `0` (`1` with `--timer precise`) | Lead time in milliseconds before tick deadline to busy-spin. When it is above 0, the margin widens to twice the lateness the timer was seen to wake with (a moving average over about 8 wake-ups), up to 4 ms. |
| `--scale-filter FILTER` | `EASYWOLF_SCALE_FILTER` | `nearest`, `linear` | `nearest` | Frame sampling algorithm when upscaling into the window. |
| `--integer-scale SWITCH`| `EASYWOLF_INTEGER_SCALE` | `on`, `off` | `off` | Lock display scaling to integer multiples (1x, 2x, 3x) with letterboxing. |
| `--pacing-log FILE` | `EASYWOLF_PACING_LOG` | Path to CSV | `none` | Log per-frame presentation latency and delta timing metrics. |
| `--game-passphrase HEX` | `EASYWOLF_GAME_PASSPHRASE` | Hexadecimal passphrase | `none` | Optional creator-provided passphrase for custom-keyed game packages. |
| `--keys-file PATH` | `EASYWOLF_KEYS_FILE` | Path to a `keys.toml` | `none` | Optional additive archive key file for future or custom framing profiles. It adds to the built-in parameters and never replaces them. The file must exist and be valid. |
| `--load-state PATH` | `EASYWOLF_LOAD_STATE` | Path to a `.ewstate` or `.ewbug.zip` | `none` | Restores a savestate (or a bug bundle's `state.ewstate`) as the game starts. Unlocks the developer keys for the session. See [Diagnostics HUD](diagnostics_hud.md#starting-from-a-state---load-state-and---paused). |
| `--paused` | `EASYWOLF_PAUSED` (`1`, `true`, `on`, `yes`) | Switch | off | Starts in the developer pause (`[PAUSED]`) on the first frame, or the loaded one; <kbd>F6</kbd> resumes and <kbd>.</kbd> steps one tick. Unlocks the developer keys for the session. |
| `--renderer MODE` | `EASYWOLF_RENDERER` | `auto`, `wgpu`, `software`<br>`softbuffer` | `auto` | Presentation backend: GPU hardware (`wgpu`), CPU software rasterizer (`software` / `softbuffer`), or auto-detection (`auto`). `auto` uses `wgpu` only on a real GPU: a software adapter (`llvmpipe`, `lavapipe`) is skipped and the CPU rasterizer is used instead, while `wgpu` accepts it. With `wgpu` the frames are drawn by the hardware scene rasterizer and presented from VRAM (a frame it cannot draw exactly, such as a map zoomed out, is drawn by the CPU); with `software` every frame is drawn by the CPU rasterizer. |
| `--pack [GAME]` | *(None)* | Optional path to a game folder or a `.zip`, `.7z` or `.rar` archive | None | Switch to packaging mode instead of playing. With `--targets` and a game, packs headlessly; otherwise opens the Console Shelf directly on the Export sheet. An archive is unpacked to a temporary folder for the run (deleted afterwards), so no manual unpacking is needed. On a release Windows build, `--pack` attaches to the console of the CMD or PowerShell that started it, so its output is visible there. |
| `--targets LIST` | `EASYWOLF_PACK_TARGETS` | Comma-separated: `windows`, `linux`, `macos`, `android`, `web`, or `all` | Opens Export sheet | With `--pack`: target platforms to package. |
| `--out DIR` | `EASYWOLF_PACK_OUT` | Directory path | `EasyWolf-Exports/<game>` | With `--pack`: destination folder for exported releases. |
| `--compress PROFILE` | `EASYWOLF_PACK_COMPRESS` | `none`, `lossless`, `balanced`, `lossy` | `none` | With `--pack`: how the `Data/` assets of every target are recompressed. `none` keeps every file; `lossless` rewrites PNGs smaller without changing a pixel; `balanced` adds a lossless audio remux through `ffmpeg` in the Windows, Linux and macOS builds when it is on the `PATH`; `lossy` also quantizes PNGs outside `MapChip/` and `TileSet/` to 256 colors. The game's own folder is never modified. |
| `--arch ARCH` | `EASYWOLF_PACK_ARCH` | `x86_64`, `x86`, `arm64` | `x86_64` | With `--pack`: the processor of the Windows (`easywolf-windows-x86_64.exe`, `-x86.exe`, `-arm64.exe`) and Linux (`easywolf-linux-x86_64`, `-arm64`) runtimes. Linux has no `x86` runtime: that target fails with a message while the others are still built. macOS, Android and Web have one release file for all. |
| `--template-dir DIR` | `EASYWOLF_TEMPLATE_DIR` | Directory path | Cached GitHub release | With `--pack`: read release templates locally (`easywolf-windows-x86_64.exe`, `easywolf-windows-x86.exe`, `easywolf-windows-arm64.exe`, `easywolf-linux-x86_64`, `easywolf-linux-arm64`, `easywolf-macos-universal.zip`, `easywolf-android.apk`, `easywolf-web.zip`, the ones `--arch` and `--targets` ask for) without downloading; checks `SHA256SUMS.txt` if present. |
| `--release-tag TAG` | `EASYWOLF_RELEASE_TAG` | Release tag (e.g. `v0.1.0-alpha`) | Latest release | With `--pack`: release tag to download templates from and cache locally. |
| `--android-key PEM` | `EASYWOLF_ANDROID_KEY` | Path to an ECDSA P-256 PEM key (PKCS#8 or SEC1), optionally with its certificate | Auto creator key: `creator-signing.pem` below `<data home>/easywolf/` (`%LOCALAPPDATA%` on Windows, `~/.local/share` elsewhere) | With `--pack`: signing key for Android `.apk` exports. RSA keys and binary keystores (`.jks`, `.p12`, `.pfx`) are refused. Keep the key that signed a published APK: Android installs an update only when the same key signs it. |
| `--config PATH` | `EASYWOLF_PACK_CONFIG` | Path to an `easywolf.toml` manifest | Auto-discovers `<game>/easywolf.toml` if present | With `--pack`: commercial distribution manifest configuring presets, locked/default settings, opt-in visible Settings rows, Quick Bar, Dev HUD, `[platform.desktop.window]` startup options, and `[controls]` (control mode, WASD movement, key remaps, semantic labels, on-screen `pad_buttons`, and `quick_bar_keys`). Bundled into Desktop, macOS, Android (`assets/easywolf.toml`), and Web (`game.zip`). |
| `--preset PRESET` | `EASYWOLF_PACK_PRESET` | `full`, `commercial`, `minimal`, `kiosk` | Manifest's `preset`, or unpackaged `full` | With `--pack`: selects or overrides the distribution preset for the bundled `easywolf.toml`. |
| `--embed-config` | `EASYWOLF_PACK_EMBED_CONFIG` | Flag (`1`/`true` in env) | `false` | With `--pack`: embeds `easywolf.toml` inside the Windows PE `RCDATA` resource or Linux ELF footer trailer (CRC32-verified) instead of writing a loose file; takes precedence over loose `easywolf.toml` at runtime. macOS always keeps `Contents/Resources/easywolf.toml` for codesign compatibility. |
| *(None)* | `EASYWOLF_SOUNDFONT` | Path to `.sf2` | Embedded `microGM` | Absolute path to custom SoundFont 2 bank for MIDI synthesis. |
| *(None)* | `EASYWOLF_AUDIO_BUFFER` | Buffer frames (e.g. `512`, `1024`) | `1024` | Primary low-latency CPAL output buffer frame count. |
| *(None)* | `EASYWOLF_LOG` / `RUST_LOG` | Directives (`vm,var,xfer`, `trace`, ...) | `none` | Engine telemetry and trace logging filter. |
| *(None)* | `EASYWOLF_WHOLE_TILE_STEP` | `0`, `1` | `0` | Debug override: move full tiles instead of half tiles. |

### Archive Key File (`keys.toml`)

`--keys-file` and `EASYWOLF_KEYS_FILE` point at an optional, additive `keys.toml` (syntax and a placeholder example: [Optional Local keys.toml](../guides/packaging_assets.md#2-optional-local-keystoml-additive-extension)). `wolf-desktop` also reads, whether or not either is set, a `keys.toml` it finds next to the executable, in the game's folder (or the folder an archive sits in), or in the OS config directory (`$XDG_CONFIG_HOME/easywolf/keys.toml` or `~/.config/easywolf/keys.toml` on Linux, `%APPDATA%\EasyWolf\keys.toml` on Windows, `~/Library/Application Support/EasyWolf/keys.toml` on macOS). The explicit file must exist and be valid, or startup stops with an error; a missing auto-discovered file is silently ignored and an invalid one is skipped with a warning. All the files found are added together. On Android the file is `keys.toml` beside `game-passphrase.txt`; in the web player, drop it on the drop zone or paste and import it in the "Archive keys (optional)" panel (kept in the browser's `localStorage`, never uploaded).

### Game.exe Compatibility Flags
| Parameter | Description |
| :--- | :--- |
| `Test_Of_Main` | Boots directly into test play mode (sets system variable 112 to 1). |
| `Use_Debug_Window` | Opens diagnostic HUD on start (used with `Test_Of_Main`). |
| `-basic <DIR>` | Overrides default `BasicData` directory. |
| `-basic2 <DIR>` | Secondary fallback base data directory. |
| `-f <DIR>` | Overrides default `Data` directory. |

---

## `tools/package_desktop.py`

Packages a WOLF RPG game into a standalone distribution directory for desktop platforms (`windows`, `linux`, `macos`). The tool automatically extracts the PE application icon (`tools/pe_icon.py`), inspects game title metadata from `Game.dat`, configures default settings, and produces a ready-to-distribute folder.

### Usage
```bash
python3 tools/package_desktop.py --game <DIR> [OPTIONS]
```

### Options
| Flag | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `--game <DIR>` | Path | *Required* | Path to the game's root folder (or its `Data` folder). |
| `--out-dir <DIR>` | Path | `dist/desktop` | Destination directory for packaged artifacts. |
| `--platform <NAME>` | Choice | `windows` | Target platform: `windows` (cross-built `Game.exe` package), `linux` (portable standalone bundle with `.desktop` launcher), or `macos` (native `.app` bundle). |
| `--target-dir <DIR>` | Path | `target/windows` or `target` | Cargo target directory to reuse or output build artifacts. |
| `--compress <PROFILE>` | Choice | `none` | Asset compression profile: `none`, `lossless` (oxipng), `balanced`, or `lossy`. |
| `--prebuilt` | Flag | `false` | Skip `cargo build` / `llvm-rc` and repack from prebuilt release templates (delegating to `wolf-desktop --pack` when available, or using `--template`). |
| `--template <PATH>` | Path | None | Path to a prebuilt template executable/archive or template directory (implies `--prebuilt`). |
| `--wolf-desktop <PATH>` | Path | Auto-detected | Path to the `wolf-desktop` binary to use in `--prebuilt` mode. |

## `tools/package_apk.py`

Packages a game into a standalone, installable Android `.apk` using `cargo-apk`, AAPT2, and the Android NDK. It embeds assets, custom SoundFonts, and extracts Android launcher icons (`tools/make_android_icon.py`).

### Usage
```bash
# Package a game by pointing to its Data folder
python3 tools/package_apk.py --data <PATH_TO_DATA> [OPTIONS]

# Package the blank engine launcher (shelf browser)
python3 tools/package_apk.py --blank [OPTIONS]

# Package the storage-access engine flavor (MANAGE_EXTERNAL_STORAGE)
python3 tools/package_apk.py --storage [OPTIONS]
```

### Options
| Flag | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `--data <DIR>` | Path | None | Path to the game's `Data` folder to bundle into app assets. |
| `--target <NAME>` | Choice | `sample` | Reference game target in `.targets/` when `--data` is not given (`sample`, `v2`, `v200`, `v224`, `v224z`, `v3`, `v300_utf8`, `v3691`, `v3733`, `v3735`). |
| `--blank` | Flag | `false` | Package no bundled game: build the blank engine launcher that discovers games installed on device storage. |
| `--storage` | Flag | `false` | Build the engine launcher with `MANAGE_EXTERNAL_STORAGE` permission as `com.easywolf.engine` (implies `--blank`; refused with `--data` or `--target`). |
| `--out-dir <DIR>` | Path | `dist/android` | Output directory for the generated `.apk` file. |
| `--soundfont <PATH>` | Path | None | Path to a `.sf2` SoundFont to bundle in addition to any found beside the game. |
| `--compress <PROFILE>` | Choice | `none` | Asset compression profile: `none`, `lossless` (oxipng), `balanced`, or `lossy`. |
| `--prebuilt` | Flag | `false` | Skip `cargo build` / `llvm-rc` and repack from prebuilt release templates (delegating to `wolf-desktop --pack` when available, or using `--template`). |
| `--template <PATH>` | Path | None | Path to a prebuilt template executable/archive or template directory (implies `--prebuilt`). |
| `--wolf-desktop <PATH>` | Path | Auto-detected | Path to the `wolf-desktop` binary to use in `--prebuilt` mode. |
| `--dev` | Flag | `false` | Build a debug APK instead of an optimized release APK. |
| `--no-smoke` | Flag | `false` | Skip the post-build smoke verification check. |
| `--prebuilt` | Flag | `false` | Skip `cargo-apk`, `aapt`, `zipalign`, and `apksigner`, repacking from a prebuilt `easywolf-android.apk` template via `wolf-desktop --pack`. |
| `--template <PATH>` | Path | None | Path to a prebuilt `easywolf-android.apk` or template directory (implies `--prebuilt`). |
| `--wolf-desktop <PATH>` | Path | Auto-detected | Path to the `wolf-desktop` binary to use in `--prebuilt` mode. |

## `tools/zip_game.py`

Packs a WOLF RPG game's `Data` folder into a ZIP archive with `Data/` at its root. Standardized for web HTTP Range streaming (`tools/range_server.py`) and standalone distribution.

### Usage
```bash
python3 tools/zip_game.py <DATA_DIR> <OUT.zip>
```

### Arguments
| Argument | Type | Description |
| :--- | :--- | :--- |
| `DATA_DIR` | Positional | Path to the game's `Data` folder (all contents are stored under `Data/` in the archive). |
| `OUT.zip` | Positional | Destination path for the `.zip` archive. |

### Invariants & Behavior
- If the archive was previously packed from the same folder and is newer than every file it would hold, it is left untouched.
- Existing `*.wolf` archives in the folder are stored with `ZIP_STORED` (uncompressed) to avoid wasteful recompression.
- The web client streams files on demand from this archive using HTTP `Range` requests without downloading the entire game upfront.

## `tools/build_windows.py`

Cross-compiles `wolf-desktop` for Windows (`x86_64-pc-windows-msvc`) with custom application icons embedded into the PE binary resource table.

### Usage
```bash
python3 tools/build_windows.py [OPTIONS]
```

### Options
| Flag | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `--out-dir <DIR>` | Path | `dist/windows` | Destination folder for the compiled executable. |
| `--target-dir <DIR>` | Path | `target/windows` | Custom cargo build directory. |
| `--icon <PATH>` | Path | None | Path to a `.ico` file to link directly into the PE executable resources. |
| `--check` | Flag | `false` | Run `cargo clippy` against the Windows target without building the final package. |

## `tools/range_server.py`

A lightweight development static file server supporting RFC 7233 HTTP `Range` requests, enabling local testing of `StreamingVfs` WebAssembly archive streaming.

### Usage
```bash
python3 tools/range_server.py [OPTIONS]
```

### Options
| Flag | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `--port <PORT>` | Integer | `8080` | Local TCP port to listen on. |
| `--bind <IP>` | String | `127.0.0.1` | Local IP address to bind. |
| `--directory <DIR>` | Path | Current directory | Root folder to serve. |

## `tools/docker_pack.py`

Containerized packaging wrapper executed inside Docker to build cross-platform game bundles without local toolchain dependencies.

### Usage
```bash
python3 tools/docker_pack.py --target <TARGET> [OPTIONS]
```

### Options
| Flag | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `--target <TARGET>` | Choice | *Required* | Target format: `web`, `linux`, or `android`. *(Note: `windows` and `macos` are rejected with guidance to use `package_desktop.py` on their native toolchains).* |
| `--game <DIR>` | Path | `/game` | Game root directory mounted inside the container. |
| `--output <DIR>` | Path | `dist/` | Destination folder relative to the game root. |
| `--soundfont <PATH>` | Path | None | Path to a `.sf2` SoundFont to bundle (for `android` target). |

## `tools/build_docs.py`

Orchestrates the build of the complete documentation portal, compiling the mdBook manual, the WebAssembly Web Player (`wolf-web`), the Rustdoc API Hub, and the Code Coverage dashboard into `docs/public/book/`.

### Usage
```bash
python3 tools/build_docs.py [OPTIONS]
```

### Options
| Flag | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `--fast` | Flag | `false` | Fast build: compiles mdBook and visual hub only, reusing existing binary assets. |
| `--no-wasm` | Flag | `false` | Skip compiling the WebAssembly Web Player. |
| `--no-api` | Flag | `false` | Skip generating Rustdoc API documentation. |
| `--no-coverage` | Flag | `false` | Skip test coverage generation. |
| `--coverage` | Flag | `false` | Force running `cargo-llvm-cov` across workspace test suites. |
| `--serve` | Flag | `false` | Start the local HTTP documentation server immediately after building. |
| `--port <PORT>` | Integer | `8080` | Port to listen on when `--serve` is active. |

## `tools/serve_docs.py`

Launches a local development HTTP server with no-cache headers for previewing the documentation portal, Rustdoc API reference, and the interactive web player.

### Usage
```bash
python3 tools/serve_docs.py [--port <PORT>]
```

### Options
| Flag | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `--port <PORT>` | Integer | `8080` | Local TCP port to bind. |

## Exit Codes

All CLI tools return standard process exit codes:
- `0`: Success.
- `1`: Validation error, missing required arguments, test failure, or Rust process error (`ExitCode::FAILURE`).
- `2`: Invalid CLI option syntax in Python tools (`argparse`), unsupported target, or custom packaging error.
