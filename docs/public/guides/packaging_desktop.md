# Standalone Desktop Packaging

Package an EasyWolf game into a portable standalone release for Windows, Linux, and macOS. `wolf-desktop --pack` builds all three with nothing else installed (see [Package Your Game](../tutorials/package_your_game.md) for a step-by-step walkthrough). Contributors building runtimes from source can use `tools/package_desktop.py` and the `just` recipes below.

## Plug-and-Play Packaging (`wolf-desktop --pack`)

You need no Rust, Python, Android SDK or `llvm-rc`: `wolf-desktop` repacks the released EasyWolf runtimes itself, in pure Rust. Windows gets `Game.exe` with the game's own icon injected into its resources, Linux a `Game` binary with `icon.png` and a `.desktop` entry (in `<game>-linux/`, so it never replaces the Windows build `<game>/` of the same run), macOS a `<Title>.app` bundle, each beside the game's `Data/`, `.wolf` archives, `Game.ini` and documents. On Linux the `Game` binary needs `libxkbcommon-x11` installed under X11 (`libxkbcommon-x11-0` on Debian and Ubuntu) and glibc 2.35 or newer.

```bash
# Build the Windows and macOS versions, headless
wolf-desktop --pack path/to/MyGame --targets windows,macos --out ./builds

# Offline, from release files you downloaded yourself
wolf-desktop --pack path/to/MyGame --targets windows --template-dir ./easywolf-release

# Straight from a .zip, .7z or .rar archive, with lossless PNG recompression
wolf-desktop --pack MyGame.zip --targets windows,linux --compress lossless

# 64-bit ARM builds for Windows and Linux
wolf-desktop --pack path/to/MyGame --targets windows,linux --arch arm64

# Open the Export sheet to choose everything on screen
wolf-desktop --pack path/to/MyGame
```

| Flag | Meaning |
| :--- | :--- |
| `--pack [GAME]` | Package the game **folder**, or the `.zip`, `.7z` or `.rar` **archive**, `GAME`. An archive is unpacked to a temporary folder (the `Data/` folder, `.wolf` archives, `Game.exe`, `Game.ini`, SoundFonts and documents; other files are left out) and that folder is deleted when the run ends; the archive is never changed. Without `--targets` (or without `GAME`) the Console Shelf opens on its Export sheet. |
| `--targets LIST` | `windows`, `linux`, `macos`, `android`, `web`, comma-separated, or `all`. |
| `--out DIR` | Output folder. Default `EasyWolf-Exports/<game>` on the Desktop, else beside the game. |
| `--template-dir DIR` | Read the release files from `DIR` (named as in the release) instead of downloading; a `SHA256SUMS.txt` there is checked. |
| `--release-tag TAG` | Download the templates of that release (default: the newest; `EASYWOLF_RELEASE_TAG`). |
| `--android-key PEM` | Sign the APK with your own ECDSA P-256 PEM key instead of the automatic creator key (see [Keep Your Android Signing Key](../tutorials/package_your_game.md#keep-your-android-signing-key)). |
| `--include-saves` | Pack the save (`.sav`) files too, for a game that ships a starter save. See [Save files and private files](#save-files-and-private-files). Environment: `EASYWOLF_PACK_INCLUDE_SAVES`. |
| `--config PATH` | Bundle a custom `easywolf.toml` distribution manifest controlling presets, locked/default settings, visible Settings rows, Dev HUD, Quick Actions, `[platform.desktop.window]` startup options (`fullscreen`, `window_scale`, `resizable`, `allow_fullscreen_toggle`), and `[controls]` (control mode, WASD movement, `[controls.keys]` remaps, `[controls.labels]`, on-screen `pad_buttons`, and `quick_bar_keys`). If omitted, `<game>/easywolf.toml` is auto-discovered. Environment: `EASYWOLF_PACK_CONFIG`. |
| `--preset full\|commercial\|minimal\|kiosk` | Select or override the distribution preset (`commercial` strips dev tools and update checks; `minimal` shows a single-page Settings sheet; `kiosk` disables Settings/Quick Actions/Dev HUD). Environment: `EASYWOLF_PACK_PRESET`. |
| `--compress none\|lossless\|balanced\|lossy` | Recompresses the assets of every target (default `none`: files as they are). `lossless` rewrites `Data/` PNGs smaller without changing a pixel, `balanced` adds a lossless audio remux through `ffmpeg` (Windows, Linux and macOS builds; skipped when `ffmpeg` is not on the `PATH`), `lossy` also reduces PNGs outside `MapChip/` and `TileSet/` to 256 colors. See [Packaging & Compression](packaging_and_compression.md). Environment: `EASYWOLF_PACK_COMPRESS`. |
| `--arch x86_64\|x86\|arm64` | The processor of the Windows (all three) and Linux (`x86_64`, `arm64`) runtimes; default `x86_64`. A Linux build for `x86` fails with a message (there is no 32-bit Linux runtime) while the other targets are still built. macOS, Android and Web use one file for all. Environment: `EASYWOLF_PACK_ARCH`. |

The templates are the files of the GitHub release (`easywolf-windows-x86_64.exe`, `easywolf-windows-x86.exe`, `easywolf-windows-arm64.exe`, `easywolf-linux-x86_64`, `easywolf-linux-arm64`, `easywolf-macos-universal.zip`, `easywolf-android.apk`, `easywolf-web.zip`). Each is downloaded once, verified against the release's `SHA256SUMS.txt` before it is kept, and cached in `$XDG_CACHE_HOME/easywolf/templates/<tag>/` (`~/.cache/easywolf/templates/<tag>/`), `%LOCALAPPDATA%\easywolf\templates\<tag>\` or `~/Library/Caches/easywolf/templates/<tag>/`. Later runs read the cache with no network request.

**On the Console Shelf:** open a game's action sheet and choose **Export / Package...**, or drop a game folder, `.zip`, `.7z` or `.rar` archive onto the window and pick **Package for Platforms...** (**Play Game** starts it instead). The Export sheet shows the game's title (editable) and icon, switches for Windows, Linux, macOS, Android and Web, the output folder, and the Android signing key; packaging runs on a worker thread, the banner lists the paths it made, and **Open Output Folder** shows them. A game that is a `.zip`, `.7z` or `.rar` archive (a dropped one, or an archive card of the shelf) is packaged directly: it is unpacked to a temporary folder for the run. The processor of the Windows and Linux builds is the `--arch` given with `--pack` (default `x86_64`). A release Windows build of `wolf-desktop` is a GUI program, but `--pack` on the command line attaches to the console of the CMD or PowerShell that started it, so its output appears there; a game started from the Explorer still opens no console.

From a source checkout, `tools/package_desktop.py --prebuilt [--template FILE_OR_DIR]` skips `cargo` and `llvm-rc` and delegates directly to `wolf-desktop --pack`.

## From a Source Checkout

> [!NOTE]
> Building runtimes from source requires Rust and Python, plus MSVC libraries for Windows cross-builds or macOS for `.app` bundles (see [Building from Source](../tutorials/building_from_source.md)). Pass `--prebuilt` to skip compilation and reuse released runtimes.

`tools/package_desktop.py` and its `just` recipes automate standalone release packaging from a source checkout. The tool inspects your game, extracts title metadata from `Game.dat`, pulls the original icon from `Game.exe`, applies optional asset compression, and produces clean, distribution-ready bundles in `dist/desktop/`.

```bash
# General syntax:
just package-desktop GAME=path/to/MyGame [PLATFORM=windows|linux|macos] [COMPRESS=none|lossless|balanced|lossy]

# Or with python:
python3 tools/package_desktop.py --game path/to/MyGame [--platform windows|linux|macos] [--compress none|lossless|balanced|lossy] [--out-dir dist/desktop]
```

> [!TIP]
> If you set the `EASYWOLF_DATA_DIR` environment variable to your game's data folder, you can omit `GAME=...` and run `just package-desktop` directly.

## Asset Discovery & Release Sanitization

`wolf-desktop --pack` and `tools/package_desktop.py` follow the same naming and clean-up rules. Both inspect and clean the release folder automatically:

1. **Flexible Source Targeting:** Accepts either the root game folder (holding `Data/` or `.wolf` archives) or the `Data/` folder directly.
2. **Title Extraction & Sanitization:** Reads the title from `Game.dat` (`wolf-parsers` in `--pack`, `tools/package_apk.py:read_game_title` in the Python tool). It normalizes the title into a filesystem-safe directory name (stripping control characters, invalid symbols, and Windows reserved device names like `CON`, `PRN`, `AUX`, `NUL`), falling back to the parent folder name if unreadable.
3. **Icon Extraction:** Automatically locates `Game.exe` in the game folder and reads its icon group (every size in `--pack`, the highest resolution in `tools/pe_icon.py`). If the game lacks a custom icon, the packager embeds the generic EasyWolf icon.
4. **Companion Document Discovery:** Retains authentic documentation files (`.txt`, `.html`, `.htm`, `.md`) such as `Readme.txt` and manuals located beside the original `Game.exe`.
5. **Save Version Record:** A release holds the engine's executable in place of the game's, and a v3 game's saves are numbered by the version of its own. The packager reads that version from `Game.exe` (else `GamePro.exe`) and writes it to `Data/easywolf-exe-version.txt`, or beside the `.wolf` archives of a game with no `Data` folder. A record the game has already is kept. See [Which version magic a save gets](../reference/formats_saves.md#which-version-magic-a-save-gets).
6. **Strict Release Sanitization:** Rejects and strips development debris and ephemeral test artifacts:
   - **System Junk:** `.DS_Store`, `Thumbs.db`, `desktop.ini`.
   - **Prohibited Root Extensions:** `.bat`, `.cmd`, `.ps1`, `.sh`, `.log`, `.csv`, `.pdb`.
   - **Runtime Logs:** Any file matching keywords like `log`, `debug`, `crash`, `error`, `output`, or `trace`.

### Save files and private files

Every way of packaging (`wolf-desktop --pack`, the Export sheet, the [packager image](packaging_and_compression.md#headless-docker-packaging), the scripts in `tools/` and `crates/wolf-web/build.sh`) treats every `.sav` file in the game folder as a save, so your own playthrough does not ship with your game. Other files that sit in a save folder, such as pictures or data, are packed as usual. The run prints one line naming the saves it left out.

- If your game ships a save on purpose, such as a starter save, add `--include-saves` or turn on **Include Save Files** (under **Distribution Profile** on the Export sheet). This packs all `.sav` files, so delete your own saves first. Android and Web builds take only the saves inside `Data/`.
- EasyWolf's signing key folder, save backups, earlier copies of saves and settings files are never packed, with or without `--include-saves`.
- A save that your game writes under a name not ending in `.sav` is not recognised, and saves inside `.wolf` archives are packed as part of the archive. Check for both before you share a build.

## Platform Distribution Bundles

Select your target operating system below to view its specific packaging commands, folder structure, and runtime architecture:

<div class="platform-tabs" data-sync="platform">
  <div class="tab-buttons">
    <button class="tab-btn active" data-tab="windows">Windows</button>
    <button class="tab-btn" data-tab="linux">Linux / Steam Deck</button>
    <button class="tab-btn" data-tab="macos">macOS</button>
  </div>
  <div class="tab-content active" data-tab="windows">
    <p><strong>Windows Packaging Commands:</strong></p>
    <pre><code class="language-bash"># Recommended: repack the released runtime (any host, no toolchain)
wolf-desktop --pack path/to/MyGame --targets windows
# From a source checkout: 'just' cross-builds from Linux/WSL or builds on Windows
just package-desktop GAME=path/to/MyGame
# Source checkout with balanced asset compression (lossless PNG + lossless audio remux)
just package-desktop GAME=path/to/MyGame COMPRESS=balanced
# Or directly with Python:
python3 tools/package_desktop.py --game path/to/MyGame --platform windows --compress balanced</code></pre>
    <p><strong>Distribution Directory Layout:</strong></p>
    <pre><code class="language-text">&lt;out&gt;/MyGame/
├── Game.exe           # 64-bit wolf-desktop executable with embedded .ico
├── Game.ini           # Original configuration or generated defaults
├── Data/              # Game assets (or Data.wolf / SE.wolf archives)
├── Readme.txt         # Companion game documentation
└── save/              # Created automatically on first play</code></pre>
    <p><strong>Windows Engineering Highlights:</strong></p>
    <ul>
      <li><strong>Fast Cross-Compilation from source (<code>tools/build_windows.py</code>):</strong> Cross-compiled from Linux or WSL targeting <code>x86_64-pc-windows-msvc</code> using <code>rust-lld</code> and Windows SDK libraries, requiring no Windows VM or <code>link.exe</code>.</li>
      <li><strong>PE Icon Resource Embedding:</strong> <code>--pack</code> rewrites the icon group in the <code>.rsrc</code> section of the released executable directly. From source, <code>tools/pe_icon.py</code> extracts the game's icon into a temporary <code>.ico</code> file, compiles it to <code>.res</code> via <code>llvm-rc</code>, and links it directly into <code>Game.exe</code>. The executable displays its authentic icon in Windows Explorer, the taskbar, and <kbd>Alt</kbd> + <kbd>Tab</kbd>.</li>
      <li><strong>Pure GUI Subsystem:</strong> Compiled with <code>#![windows_subsystem = "windows"]</code>. Double-clicking <code>Game.exe</code> in Explorer launches the game immediately without flashing an unwanted black console command prompt.</li>
      <li><strong>Native Win32 Error Dialogs:</strong> If a startup failure occurs (e.g. missing data directory), the release build intercepts the error and displays a modal Win32 <code>MessageBoxW</code> error dialog titled <strong>EasyWolf</strong>.</li>
      <li><strong>Static CRT &amp; Embedded SoundFont:</strong> Links the C runtime statically (<code>+crt-static</code>) and embeds General MIDI SoundFont synthesis data (<code>soundfont.sf2</code>) directly inside <code>Game.exe</code>, requiring zero external DLLs or system soundbanks.</li>
      <li><strong>Game.ini Compatibility:</strong> Copies the game's existing <code>Game.ini</code>. If absent, generates an authentic default configuration with standard window mode and screenshot flags.</li>
    </ul>
  </div>
  <div class="tab-content" data-tab="linux">
    <p><strong>Linux &amp; Steam Deck Packaging Commands:</strong></p>
    <pre><code class="language-bash"># Recommended: repack the released runtime (any host, no toolchain)
wolf-desktop --pack path/to/MyGame --targets linux
# From a source checkout, on a Linux host
just package-desktop-linux GAME=path/to/MyGame
# Source checkout with balanced asset compression
just package-desktop-linux GAME=path/to/MyGame COMPRESS=balanced
# Or directly with Python:
python3 tools/package_desktop.py --game path/to/MyGame --platform linux --compress balanced</code></pre>
    <p><strong>Distribution Directory Layout:</strong></p>
    <pre><code class="language-text">&lt;out&gt;/MyGame-linux/   # dist/desktop/MyGame/ from tools/package_desktop.py
├── Game               # Native x86_64 ELF binary (executable permissions 0755)
├── Game.ini           # Configuration defaults
├── Data/              # Game assets or .wolf packages
├── icon.png           # Extracted 32-bit RGBA application icon
├── mygame.desktop     # FreeDesktop launcher shortcut (0755)
├── Readme.txt         # Companion documentation
└── save/</code></pre>
    <p><strong>Steam Deck &amp; Linux Highlights:</strong></p>
    <ul>
      <li><strong>Zero Translation Overhead:</strong> Unlike original WOLF RPG Editor titles that rely on Wine or Proton translation layers, EasyWolf compiles to a native Linux binary rendering via Vulkan/OpenGL ES (<code>wgpu</code>) and low-latency audio via ALSA / PulseAudio / PipeWire (<code>cpal</code>).</li>
      <li><strong>FreeDesktop Launcher:</strong> Generates a pre-configured, executable <code>&lt;slug&gt;.desktop</code> entry with <code>Exec=./Game</code>, <code>Icon=icon</code>, and <code>Terminal=false</code>.</li>
      <li><strong>SteamOS Gaming Mode:</strong> In SteamOS Desktop Mode, right-click <code>Game</code> or <code>&lt;slug&gt;.desktop</code> and select <strong>"Add to Steam"</strong>. The game appears directly in your Steam Deck Gaming Mode library with native gamepad controls.</li>
    </ul>
  </div>
  <div class="tab-content" data-tab="macos">
    <p><strong>macOS Packaging Commands:</strong></p>
    <pre><code class="language-bash"># Recommended: repack the released universal runtime (any host, no Mac needed)
wolf-desktop --pack path/to/MyGame --targets macos
# From a source checkout, on a macOS host
just package-desktop-macos GAME=path/to/MyGame
# Source checkout with balanced asset compression
just package-desktop-macos GAME=path/to/MyGame COMPRESS=balanced
# Or directly with Python:
python3 tools/package_desktop.py --game path/to/MyGame --platform macos --compress balanced</code></pre>
    <p><strong>Distribution Directory Layout:</strong></p>
    <pre><code class="language-text">&lt;out&gt;/MyGame.app/
└── Contents/
    ├── MacOS/
    │   └── Game       # Native Mach-O executable (0755)
    ├── Resources/
    │   ├── Data/      # Game data directory or .wolf packages
    │   ├── Game.ini   # Configuration defaults
    │   ├── icon.png   # 32-bit RGBA application icon
    │   ├── icon.icns  # Bundle icon (written by --pack)
    │   └── Readme.txt # Companion documentation
    └── Info.plist     # macOS bundle metadata</code></pre>
    <p><strong>macOS Bundle Architecture:</strong></p>
    <ul>
      <li><strong>Standard Application Bundle:</strong> Generates a standalone <code>.app</code> bundle conforming to Apple's bundle specifications with <code>Contents/MacOS</code> and <code>Contents/Resources</code>.</li>
      <li><strong>Info.plist Metadata:</strong> Defines essential bundle attributes (<code>CFBundleExecutable</code>, <code>CFBundleIdentifier</code>, <code>CFBundlePackageType</code>, <code>CFBundleIconFile</code>).</li>
      <li><strong>Metal &amp; CoreAudio:</strong> Native hardware-accelerated presentation via Metal (<code>wgpu</code>) and low-latency audio via Apple CoreAudio.</li>
    </ul>
  </div>
</div>

## Direct Archive Playback & Console Shelf

`wolf-desktop` provides flexible playback capabilities beyond standalone unzipped releases:

### Direct Archive Sideloading

From the command line (or by dragging an archive onto `wolf-desktop.exe`), you can run unencrypted, single-volume archives directly without extracting them to disk:

```bash
# Launch a compressed archive directly
wolf-desktop path/to/MyGame.zip
wolf-desktop path/to/MyGame.7z
wolf-desktop path/to/MyGame.rar
```

- **`.zip` vs. `.7z` / `.rar`:** `.zip` files read only their central directory at startup and inflate loose files on demand (though any `.wolf` containers inside the `.zip` are loaded whole into RAM at launch). `.7z` and `.rar` files decode the entire game into RAM at startup; for fastest launch and lowest memory usage, extract `.7z`/`.rar` downloads (and `.zip` archives holding large `.wolf` packages) into a game folder. See [Storage Layout & Loading Speed](packaging_assets.md#storage-layout--loading-speed).
- **Archive Save Redirection:** When playing from an archive, save files are automatically isolated into a `MyGame.saves/` folder alongside the archive. If the archive sits in a read-only directory, saves fall back safely to:
  - **Linux / macOS:** `$XDG_DATA_HOME/easywolf/saves/<slug>` (default `~/.local/share/easywolf/saves/<slug>`)
  - **Windows:** `%LOCALAPPDATA%\easywolf\saves\<slug>`
- **Game Folder of an Archive Game:** When the game folder itself holds `Data.wolf` (or `BasicData.wolf`) beside `Game.exe`, that folder is the game folder: its `Save/` folder, text files and bundled `*.ttf`/`*.otf`/`*.ttc` fonts are used where they are, not those of its parent folder. A folder named `Data` (any letter case) is never taken for the game folder, even when it holds only split archives (`Data/BasicData.wolf`, `Data/MapData.wolf`) and no loose `BasicData/`: the folder around it is the game folder, so the fonts beside `Game.exe` are found.

### The Console Shelf Launcher

When `wolf-desktop` is launched without a game argument (and no `Data/` folder is present beside the binary), it opens the interactive **Console Shelf Launcher**:
- **Game Library Discovery:** Automatically scans for game folders and `.zip` archives inside a `Games/` directory beside the executable or in your user data directory (`~/.local/share/easywolf/Games` / `%LOCALAPPDATA%\easywolf\Games`). Unextracted `.7z` and `.rar` files in `Games/` appear as installable cards and must be unpacked into `Games/` before launching from the shelf.
- **Slint-Powered GUI:** Browse your game library visually with titles and extracted icons.
- **Unified Settings:** Press <kbd>F2</kbd> or click the gear icon to configure display, audio, and gamepad preferences before launching any title.

## In-Game Settings Modal & Diagnostics

While playing on desktop, EasyWolf provides built-in keyboard and gamepad shortcuts for runtime calibration:

### In-Game Settings Modal (<kbd>F2</kbd>)

Press <kbd>F2</kbd> (or <kbd>Start</kbd> on gamepad) to open the interactive settings overlay:

| Navigation Key | Action |
| :--- | :--- |
| <kbd>▲</kbd> <kbd>▼</kbd> | Move between options |
| <kbd>◄</kbd> <kbd>►</kbd> | Adjust sliders and toggle switches |
| <kbd>Enter</kbd> / <kbd>Space</kbd> / <kbd>Z</kbd> | Confirm selection |
| <kbd>Esc</kbd> / <kbd>X</kbd> | Close settings modal |
| <kbd>Tab</kbd> / <kbd>PageDown</kbd> | Next settings tab |
| <kbd>PageUp</kbd> | Previous settings tab |
| <kbd>Delete</kbd> / <kbd>R</kbd> | Reset current tab to default values |

- **Display Settings:** Configure aspect ratio scaling (`aspect_fit`, `integer_scale`, `stretch`), texture filtering (`nearest`, `sharp_bilinear` for crisp texel centers with smooth seams, `linear`, `crt`, `lcd`), **High-Refresh Interpolation** (`frame_interpolation`, default on), **Subpixel Smooth Scrolling** (`subpixel_scrolling`, default on on GPU), **Smooth Camera Follow** (`camera_smoothing`: `off`, `subtle`, or `smooth`), **Extend Map**, **VSync Mode** (`auto`, `mailbox`, `adaptive`, `off`), and Dark/Light/System UI theme.
  - **Extend Map (Widescreen):** draws more of the map around the game's own screen so a wider (or taller) window is filled to its edges. A map no bigger than the game's screen, such as a title map, has nothing more to show, so it stays centered with black margins.
  - **UI Size:** the interface (settings, library, HUD) is laid out for a desktop: a logical short side of 720 pixels, so a 1080p screen is 1.5x, 1440p 2x and 4K 3x, and a window smaller than that stays 1:1. **UI Size** picks **Small** (85%), **Medium** (100%), or **Large** (120%) on top of that base. Android and touch browsers keep their own phone and tablet layouts.
- **Audio Sliders:** Independent volume controls for Master, BGM, and Sound Effects (0–100%), and SoundFont bank selection.
- **Keyboard & Gamepad Mapping (Controls tab):** Rebind the Confirm, Cancel, and Sub keys (synchronized with `SysVar[52..=54]`; a key another row holds is swapped between the two), and pick the gamepad **Confirm Button**: Xbox layout (<kbd>A</kbd> confirms, <kbd>B</kbd> cancels) or Nintendo layout (<kbd>B</kbd> confirms, <kbd>A</kbd> cancels).
- **Developer Options:** Toggle no-clip mode, fast-forward multiplier (2x–10x), collision overlay, and event ID visualization.

### Diagnostic Shortcuts

- **Diagnostics HUD (`F1`, `F3`, `F8`, `F7`, `F9`):** Opens the live diagnostic overlay (`F1`/`F3`/`F8` Engine, `F7` Pictures, `F9` Variables; `Tab` cycles all five tabs; `hud_mode` in Settings sets Off / Minimal / Standard / Detailed). Disabled automatically when a packaged manifest sets `[ui] dev_hud = false`.
- **Soft Reset (`F12`):** Restarts the engine and returns to the game's title screen.

## Common CLI Switches & Runtime Options

When testing or launching packaged games from the terminal, `wolf-desktop` provides several switches to customize presentation:

```bash
# Launch with sharp integer scaling and nearest-neighbor filtering
wolf-desktop path/to/MyGame --integer-scale on --scale-filter nearest

# Force low-latency tearing-free presentation
wolf-desktop path/to/MyGame --present-mode mailbox

# Launch a packaged game with an explicit creator-supplied passphrase
wolf-desktop path/to/MyGame.zip --game-passphrase "00010203"

# Add an optional local keys.toml (additive; never replaces the built-in parameters)
wolf-desktop path/to/MyGame.zip --keys-file path/to/keys.toml
```

> [!TIP]
> For the exhaustive reference of all flags, environment variables, timing switches (`--timer`, `--spin-ms`, `--tick-source`), and frame latency controls, consult the [CLI Packaging & Runtime Reference](../reference/cli_tools.md#wolf-desktop-runtime-flags--environment-variables).
