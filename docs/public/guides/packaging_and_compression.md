# Game Packaging & Asset Compression Guide

Package any WOLF RPG Editor game for Windows, Linux, macOS, Android, and the Web, and optionally compress its assets for smaller downloads.

The fastest method uses only the EasyWolf desktop app (`wolf-desktop --pack`, or the **Export / Package...** sheet in the Console Shelf) with no compiler, SDK, or Docker. For a beginner walkthrough, see [Package Your Game](../tutorials/package_your_game.md). For deeper topics, jump to [Commercial Configuration (`easywolf.toml`)](packaging_commercial_config.md), [Standalone Desktop Binaries](packaging_desktop.md), [Asset Packaging & Archive Formats](packaging_assets.md), or [Web PWA & Android Distribution](packaging_mobile_web.md).

<div class="interactive-command-builder" id="package-command-builder">
  <div class="builder-header-row">
    <div class="builder-header">Interactive Packaging Command Generator</div>
    <div class="builder-actions">
      <button type="button" class="builder-action-btn" data-action="reset">Reset</button>
      <button type="button" class="builder-action-btn primary" data-action="copy">Copy</button>
    </div>
  </div>
  <div class="builder-grid">
    <div class="builder-field">
      <label for="pkg-gamedir">Game Folder or Archive (<code>--pack</code>):</label>
      <input type="text" id="pkg-gamedir" value="./MyWolfGame">
    </div>
    <div class="builder-field">
      <label for="pkg-platform">Target Platform (<code>--targets</code>):</label>
      <select id="pkg-platform">
        <option value="all">all</option>
        <option value="windows">windows</option>
        <option value="linux">linux</option>
        <option value="macos">macos</option>
        <option value="android">android</option>
        <option value="web">web</option>
        <option value="android,web">android,web</option>
      </select>
    </div>
    <div class="builder-field">
      <label for="pkg-outdir">Output Folder (<code>--out</code>, optional):</label>
      <input type="text" id="pkg-outdir" value="" placeholder="Default: EasyWolf-Exports/&lt;game&gt;">
    </div>
    <div class="builder-field" data-field="preset">
      <label for="pkg-preset">Distribution Preset (<code>--preset</code>):</label>
      <select id="pkg-preset">
        <option value="full">full</option>
        <option value="commercial">commercial</option>
        <option value="minimal">minimal</option>
        <option value="kiosk">kiosk</option>
      </select>
    </div>
    <div class="builder-field" data-field="config">
      <label for="pkg-config">Manifest File (<code>--config</code>, optional):</label>
      <input type="text" id="pkg-config" value="" placeholder="Auto-detects easywolf.toml">
    </div>
    <div class="builder-field" data-field="compress">
      <label for="pkg-compress-profile">Compression (<code>--compress</code>):</label>
      <select id="pkg-compress-profile">
        <option value="none">none</option>
        <option value="lossless">lossless</option>
        <option value="balanced">balanced</option>
        <option value="lossy">lossy</option>
      </select>
    </div>
    <div class="builder-field" data-field="arch">
      <label for="pkg-arch">Desktop Arch (<code>--arch</code>):</label>
      <select id="pkg-arch">
        <option value="x86_64">x86_64</option>
        <option value="arm64">arm64</option>
        <option value="x86">x86</option>
      </select>
    </div>
    <div class="builder-field" data-field="key">
      <label for="pkg-key">Android Key PEM (<code>--android-key</code>, optional):</label>
      <input type="text" id="pkg-key" value="" placeholder="Default: automatic creator key">
    </div>
    <div class="builder-field" data-field="template-dir">
      <label for="pkg-template-dir">Local Templates (<code>--template-dir</code>, optional):</label>
      <input type="text" id="pkg-template-dir" value="" placeholder="Offline runtime templates folder">
    </div>
    <div class="builder-field" data-field="release-tag">
      <label for="pkg-release-tag">Release Tag (<code>--release-tag</code>, optional):</label>
      <input type="text" id="pkg-release-tag" value="" placeholder="Default: latest release">
    </div>
    <div class="builder-field checkboxes" data-field="embed-config">
      <label><input type="checkbox" id="pkg-embed-config"> <code>--embed-config</code></label>
    </div>
  </div>
  <div class="builder-warning" hidden></div>
  <div class="builder-output">
    <pre><code class="language-bash hljs" id="pkg-output-code">wolf-desktop --pack ./MyWolfGame --targets all</code></pre>
  </div>
  <div class="builder-explain"></div>
</div>

## Plug-and-Play Packaging (`wolf-desktop --pack`)

`wolf-desktop` (the EasyWolf desktop app, `easywolf-windows-*.exe`, `easywolf-linux-*` or the macOS download) packages a game for every platform by itself. It downloads the released EasyWolf runtimes for the platforms you pick, once each, verified against the release's `SHA256SUMS.txt` and then cached for offline use. It then repacks them around your game in pure Rust. No compiler, `llvm-rc`, `aapt`, `zipalign`, `apksigner`, Android SDK, Java or Docker is involved.

```bash
# Every platform, headless
wolf-desktop --pack path/to/MyGame --targets all --out ./builds

# From an archive, with lossless PNG recompression and 64-bit ARM desktop runtimes
wolf-desktop --pack MyGame.7z --targets windows,linux --compress lossless --arch arm64

# On screen: the Console Shelf's Export sheet (also reached by dropping a game folder or a
# .zip / .7z / .rar archive on the window and choosing "Package for Platforms...")
wolf-desktop --pack
```

| Platform | Output (in the `--out` folder) |
| :--- | :--- |
| Windows | `<game>/` with `Game.exe` (the game's icon injected into its resources), `Game.ini`, `Data/` or `.wolf` archives, documents |
| Linux | `<game>-linux/` with `Game`, `Game.ini`, `Data/`, `icon.png` and a `<slug>.desktop` entry |
| macOS | `<game>.app` |
| Android | `<game>.apk`, signed (APK Signature Scheme v1 + v2, ECDSA P-256) |
| Web | `<game>-web/`: the PWA shell, `game.zip` (stored entries for HTTP Range streaming) and an `index.html` that boots it |

`--targets` takes `windows`, `linux`, `macos`, `android`, `web` or `all`. `GAME` is the game folder, its `Data/` folder, or a `.zip`, `.7z` or `.rar` archive (unpacked to a temporary folder for the run and removed after). The other options:

- `--out DIR`: the output folder. Default `EasyWolf-Exports/<game>` on the Desktop, else beside the game.
- `--template-dir DIR`: read the release files from a folder (no network).
- `--release-tag TAG`: pin a release.
- `--android-key PEM`: sign the APK with your own ECDSA P-256 PEM key instead of the automatic creator key.
- `--include-saves` (`EASYWOLF_PACK_INCLUDE_SAVES`): pack the save (`.sav`) files too.
- `--config PATH` (`EASYWOLF_PACK_CONFIG`): bundle a specific `easywolf.toml` distribution manifest (if omitted, `easywolf.toml` in the game folder is auto-discovered). Controls presets, locked/default settings, visible Settings rows, Quick Actions, Dev HUD, desktop startup window options, and `[controls]` (control mode `hybrid`/`gamepad`/`touch_only`/`mouse_direct`, WASD movement, `[controls.keys]` remaps, `[controls.labels]` semantic names, `pad_buttons` layout, and explicit `quick_bar_keys`) across every target (`easywolf.toml` on Desktop/macOS, `assets/easywolf.toml` in APK, and `easywolf.toml` inside Web `game.zip`).
- `--preset full|commercial|minimal|kiosk` (`EASYWOLF_PACK_PRESET`): choose a built-in commercial distribution preset (`commercial` locks off dev tools/update checks; `minimal` collapses Settings into a single compact sheet; `kiosk` disables Settings, Quick Actions, and Dev HUD).
- `--arch x86_64|x86|arm64` (`EASYWOLF_PACK_ARCH`, default `x86_64`): picks the Windows and Linux runtimes. Linux has no `x86`.
- `--compress none|lossless|balanced|lossy`: recompresses the assets of every target in pure Rust, with the profiles described [below](#automated-release-compression-profiles---compress). `lossless` rewrites PNGs smaller without changing a pixel. `balanced` adds a lossless `ffmpeg` audio remux in the desktop builds when `ffmpeg` is on the `PATH`. `lossy` also reduces PNGs outside `MapChip/` and `TileSet/` to 256 colors.

The full reference is in the [desktop guide](packaging_desktop.html#plug-and-play-packaging-wolf-desktop---pack) and the [mobile and web guide](packaging_mobile_web.html). The signing key and offline use are explained in the [Package Your Game](../tutorials/package_your_game.md) tutorial.

**Your saves stay out.** A packaged game holds no `.sav` file, so your own playthrough does not ship with it, and the run prints one line naming the files it left out. Other files in a save folder, such as pictures or data, are packed as usual. If your game ships a save on purpose, such as a starter save, add `--include-saves` (or turn on **Include Save Files** on the Export sheet) after deleting your own saves. Android and Web builds take only the saves inside `Data/`. EasyWolf's signing key folder, save backups and settings files are never packed. The rule goes by the `.sav` name and does not look inside `.wolf` archives; see [Save files and private files](packaging_desktop.md#save-files-and-private-files).

## Asset Compression Techniques

Games distributed for mobile devices or web browsers benefit significantly from asset compression. EasyWolf supports both automated release compression profiles and manual command-line optimization pipelines.

### Automated Release Compression Profiles (`--compress`)

EasyWolf provides an automated, multi-profile asset compression pipeline. `wolf-desktop --pack --compress PROFILE` applies it in pure Rust to every target (Windows, Linux, macOS, Android and Web), and `tools/compress_release.py` does the same for `tools/package_desktop.py`, `tools/package_apk.py`, and the workspace `justfile`.

> [!NOTE]
> The profiles of `wolf-desktop --pack` need no external tool: PNGs are recompressed in pure Rust (`lossy` quantizes them in pure Rust too), and only the audio remux of `balanced` calls `ffmpeg`, when it is on the `PATH`. It leaves the audio as it is otherwise, and in the Android and Web builds. A file that cannot be made smaller is kept byte for byte, and PNGs below `MapChip/` and `TileSet/` are never quantized. The tables below describe the Python tools; their `lossy` and `balanced` audio steps differ (`pngquant`, Vorbis re-encoding).

| Profile | Image Optimization | Audio Optimization | External Tools Required |
| :--- | :--- | :--- | :--- |
| `none` *(default)* | None (pass-through) | None (pass-through) | None |
| `lossless` | PNG IDAT zlib-9 recompression (15% – 30%) | None (pass-through) | None *(pure Rust / Python)*; Python script auto-upgrades to `oxipng` if detected |
| `balanced` | Lossless PNG optimization | Desktop lossless `ffmpeg -c copy` remux in `wolf-desktop --pack` (`tools/compress_release.py` leaves audio unchanged) | `ffmpeg` (optional; skipped if missing) |
| `lossy` | 8-bit RGBA palette quantization (pure Rust in `--pack`, `pngquant` in Python script) | Same as `balanced` | `pngquant` (for Python script only; falls back to lossless PNG) |

#### Rules of Thumb by Distribution Channel

| Channel | Recommended Profile | Rationale |
| :--- | :--- | :--- |
| **Steam / GOG (Desktop)** | `lossless` or `balanced` | Players have unmetered broadband; maximizes audio fidelity while eliminating redundant PNG bloat. |
| **Google Play / Mobile APK** | `balanced` | Keeps standalone APK below store download caps while converting heavy PCM WAV effects into Vorbis. |
| **itch.io / Web PWA** | `balanced` or `lossy` | Drastically reduces HTTP 206 chunk payload sizes and initial boot time over mobile cellular connections. |

#### Zero-Corruption Safety Guarantees
- **Non-Destructive Staging:** The compression pipeline **never** modifies the game author's original source directory. Compression is performed exclusively on staged release copies (`dist/desktop/.../Data` or temporary APK build roots).
- **TileSet & Character Chip Protection:** WOLF RPG games rely strictly on color-key transparency (the top-left pixel defines transparent magenta/black) and pixel-grid alignment across contiguous 16x16 / 32x32 tiles. Lossy palette quantization would shift palette indexes, corrupting transparency keys and introducing tile seam bleeding. Therefore, files located in `Data/BasicData/TileSet/` and `Data/CharaChip/` are **strictly shielded** from lossy quantization and are only compressed losslessly.

#### Standalone Optimization Tool (`tools/compress_release.py`)
You can also run the optimizer directly on any staged game data directory:

```bash
# Lossless pure-Python / oxipng compression
python3 tools/compress_release.py path/to/staged/Data --profile lossless

# Balanced profile (lossless PNGs + Vorbis audio)
python3 tools/compress_release.py path/to/staged/Data --profile balanced

# Lossy profile with verbose logs
python3 tools/compress_release.py path/to/staged/Data --profile lossy -v
```

### Lossless Image Optimization (`oxipng`)

WOLF RPG games frequently include thousands of unoptimized 32-bit PNG pictures and tilesets. Run `oxipng` to compress PNG assets losslessly without altering image dimensions or color profiles:

```bash
oxipng -o 4 --strip all --recursive path/to/game/Data/
```
*Average savings: 20% – 45% reduction in total game size with zero loss in visual quality.*

### Lossless & Lossy Audio Optimization

1. **WAV to FLAC / Ogg Vorbis:**
   Convert uncompressed 16-bit PCM `.wav` sound effects to high-quality Ogg Vorbis (Quality 6–8) or FLAC:
   ```bash
   ffmpeg -i sfx.wav -c:a libvorbis -q:a 7 sfx.ogg
   ```
2. **Audio Downsampling for Mobile:**
   For space-constrained APKs or web games on limited cellular bandwidth, downsample background music to 32kbps–64kbps Opus/Vorbis:
   ```bash
   ffmpeg -i bgm.ogg -c:a libopus -b:a 48k bgm.opus
   ```
3. **Preserving Loop Tags:**
   When re-encoding audio tracks, preserve `<LOOPSTART>` and `<LOOPLENGTH>` metadata tags in the Vorbis comment headers (which `crates/wolf-core/src/audio_loop.rs` parses for seamless looping):
   ```bash
   ffmpeg -i input.wav -c:a libvorbis -q:a 7 \
       -metadata LOOPSTART=44100 -metadata LOOPLENGTH=882000 output.ogg
   ```

## Building Packages from a Source Checkout

> [!NOTE]
> This section is for engine contributors. These tools compile the runtimes from source, so they need the full toolchain of [Building from Source](../tutorials/building_from_source.md): Rust and Python for every target, plus cargo-apk, the Android SDK and NDK and a JDK for Android, and `wasm-bindgen` for the web. To package a game with the released runtimes, use [`wolf-desktop --pack`](#plug-and-play-packaging-wolf-desktop---pack) instead. Each Python tool also accepts `--prebuilt [--template ...]`, which skips its build step and hands the work to `wolf-desktop --pack`.

The Python tools in `tools/` wrap the platform build toolchains.

### Desktop Standalone Executables (`tools/package_desktop.py`)

Packages a game into a standalone distribution directory or application bundle containing `wolf-desktop` and the game's data files:

```bash
# Package a standalone Windows x86_64 folder
python3 tools/package_desktop.py --platform windows --game path/to/game/ --out-dir dist/

# Package with automated lossless compression (built-in zlib level 9 or oxipng)
python3 tools/package_desktop.py --platform windows --game path/to/game/ --compress lossless --out-dir dist/

# Package a Linux standalone folder with balanced compression (lossless PNG + Vorbis audio)
python3 tools/package_desktop.py --platform linux --game path/to/game/ --compress balanced --out-dir dist/

# Package a macOS .app bundle
python3 tools/package_desktop.py --platform macos --game path/to/game/ --out-dir dist/
```

Or using `just` recipes directly from the workspace:

```bash
# Windows x86_64 standalone package
just package-desktop GAME=path/to/game COMPRESS=lossless

# Linux portable package
just package-desktop-linux GAME=path/to/game COMPRESS=balanced

# macOS .app bundle
just package-desktop-macos GAME=path/to/game COMPRESS=lossless
```

- **Metadata Extraction:** The tool extracts title metadata from `Game.dat` and the game's icon from `Game.exe` via `tools/pe_icon.py`, embedding them into the output binary.
- **Save Version Record:** The version of the game's `Game.exe` (else `GamePro.exe`) travels with every release, so v3 saves get the number the game's own build writes ([details](../reference/formats_saves.md#which-version-magic-a-save-gets)).
- **Embedded SoundFont:** `wolf-desktop` statically embeds default SoundFont synthesis data, so no external soundbank files are required.

### Standalone Android APK (`tools/package_apk.py`)

Packages a single game into an installable `.apk`:

```bash
# Standard APK packaging
python3 tools/package_apk.py \
    --data path/to/game/Data \
    --out-dir dist/

# Packaging with balanced compression (lossless PNG + Vorbis audio)
python3 tools/package_apk.py \
    --data path/to/game/Data \
    --compress balanced \
    --out-dir dist/

# Or via justfile recipe
just apk GAME=path/to/game COMPRESS=balanced
```

Features provided automatically:
- **Two-Tier Compression:** Media assets (`.png`, `.ogg`, `.mp3`, `.wolf`, `.sf2`) are packaged uncompressed (`ZIP_STORED`) so the Android runtime can `mmap` them directly without RAM/storage overhead. Database tables and event scripts (`.dat`, `.mps`) are `ZIP_DEFLATED` to minimize download size.
- Programmatic adaptive icon generation from the game's icon or title graphic (`tools/make_android_icon.py`).
- SoundFont embedding via `--soundfont /path/to/soundfont.sf2` for instant offline MIDI synthesis.
- NativeActivity rendering with AAudio and touch-to-gamepad mapping.

To build the engine launcher flavor with All-files access (`MANAGE_EXTERNAL_STORAGE`):

```bash
python3 tools/package_apk.py --blank --storage --out-dir dist/
```

### Headless Docker Packaging

The packager image packages a game for the web, Linux or Android with only Docker on the machine. It is built from the repository's `Dockerfile` by `.github/workflows/docker.yml`. Run it from the game's folder:

```bash
docker run --rm -v "$(pwd):/game" ghcr.io/mysterken/easywolf/easywolf-pack:latest --target web --output dist/
docker run --rm -v "$(pwd):/game" ghcr.io/mysterken/easywolf/easywolf-pack:latest --target linux
docker run --rm -v "$(pwd):/game" -v easywolf-cache:/cache \
    ghcr.io/mysterken/easywolf/easywolf-pack:latest --target android
```

**What is downloaded.** The image contains no Android SDK or NDK.

- `web` and `linux` compile the engine inside the container, so each run downloads the Rust libraries from [crates.io](https://crates.io) and takes several minutes. They need the network.
- `android` compiles nothing. It puts the game into `easywolf-android.apk` of the EasyWolf release of the image's own version, downloaded from this project's GitHub releases on the first Android package and checked against the release's `SHA256SUMS.txt`. The `/cache` volume keeps it, and later packages of the same version need no network.

**Android signing.** Without `--android-key`, the first package makes a key and keeps it in `signing-key/` in the game's folder. Android installs an update only when the same key signs it, so back that folder up, and do not share it with the game. `--android-key` takes your own ECDSA P-256 key in PEM form. RSA keys and Java keystores are refused.

**Other options.**

- `--release-tag v0.1.0` takes the Android app from another release, and the packager says that it is not its own version.
- `--template-dir DIR` reads `easywolf-android.apk` from a folder instead of downloading it.
- `--soundfont FILE.sf2` gives a SoundFont to a game whose folder holds none.
- `--include-saves` packs the save files too. In the image, only the `android` target leaves saves out: the `web` and `linux` targets copy `Data/` as it is, so remove your saves from it first.
- A game's `easywolf.toml` is applied to the APK, as by `wolf-desktop --pack`.

Paths are relative to the game's folder. The APK is `dist/android/game.apk`.

The image of 0.1.0 worked differently for Android: it built the app from source. A command that passed `CARGO_APK_RELEASE_KEYSTORE` now stops with a message.

Images of releases after 0.1.0 can be checked the same way as the release files:

```bash
gh attestation verify oci://ghcr.io/mysterken/easywolf/easywolf-pack:latest --repo Mysterken/EasyWolf
```

### Web Streaming Packages (`tools/zip_game.py`)

For browser deployment, EasyWolf streams assets on demand rather than requiring players to download the entire game upfront.

`wolf-desktop --pack --targets web` writes this archive for you. To prepare one by hand, for a web client you built yourself:

1. **Pack Assets with `tools/zip_game.py`:**
   ```bash
   python3 tools/zip_game.py path/to/MyGame/Data dist/web/game.zip
   ```
   This generates an uncompressed-central-directory ZIP archive optimized for HTTP Range requests.

2. **Test Locally with `tools/range_server.py`:**
   ```bash
   python3 tools/range_server.py --directory dist/web --port 8080
   ```

3. **Stream via the Web Player:**
   Open the web player with the `?stream=` parameter:
   ```text
   http://localhost:8080/?stream=game.zip
   ```
