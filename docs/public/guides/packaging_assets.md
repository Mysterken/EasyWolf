# Asset Packaging & Archive Formats

A practical guide to organizing WOLF RPG Editor assets, mounting `.wolf` archive packages, configuring translation/mod overlays, and generating streaming-optimized ZIP packages for the web.

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#vfs-container-resolution-pipeline">VFS Container Resolution Pipeline</a></li>
    <li><a href="#asset-directory-layout--organization">Asset Directory Layout & Organization</a></li>
    <li><a href="#storage-layout--loading-speed">Storage Layout & Loading Speed</a></li>
    <li><a href="#web-streaming-zip-packaging--tools-zip_game-py">Web Streaming ZIP Packaging (tools/zip_game.py)</a></li>
    <li><a href="#tiered-streaming-architecture--webassembly">Tiered Streaming Architecture (WebAssembly)</a></li>
    <li><a href="#package-passphrases--protected-games">Package Passphrases & Protected Games</a></li>
    <li><a href="#supported-asset-media-formats">Supported Asset Media Formats</a></li>
  </ul>
</details>

> [!NOTE]
> **Looking for binary format references?**
> - See [Format Overview & Container Architecture](../reference/formats_overview.md) and [wolf-parsers Architecture](../explanation/internals_parsers.md) for unprotected `.dat`, `.mps`, and `.sav` format details.

---

## VFS Container Resolution Pipeline

When the engine requests a file (`AssetLoader::load("SE/hit.wav")`), the virtual filesystem navigates a deterministic resolution cascade across loose files and mounted container packages:

```mermaid
flowchart TD
    Req["Request Asset Path<br/>e.g. 'SE/hit.wav'"] --> Loose{"Exists on disk as<br/>loose file in Data/?"}
    Loose -- Yes --> ReadDisk["Return Loose File<br/>(Dev Modding & Patch Priority)"]
    Loose -- No --> RootWolf{"Exists in root<br/>'Data.wolf'?"}
    RootWolf -- Yes --> ReadRoot["Read from Data.wolf TOC<br/>(Root Mount)"]
    RootWolf -- No --> PrefixWolf{"Exists in prefix container<br/>'SE.wolf' → 'SE/'?"}
    PrefixWolf -- Yes --> ReadPrefix["Read from SE.wolf TOC<br/>(Prefix Mount)"]
    PrefixWolf -- No --> SideloadArchive{"Mounted .zip, .7z, or .rar<br/>archive?"}
    SideloadArchive -- Yes --> ReadArchive["Read from Archive VFS"]
    SideloadArchive -- No --> Fail["Return NotFound / Fallback"]
```

### Key Resolution Rules

1. **Loose-File Precedence (Modding & Patches):** Unpacked files inside `Data/` always take priority over packaged `.wolf` files. This enables rapid translation patching, texture replacement, and live script editing without rebuilding packages.
2. **Container Prefixing:**
   - Containers named `Data.wolf` (or `data.wolf`) mount directly as the root of the `Data/` virtual directory tree.
   - Sibling packages automatically mount into subdirectories matching their file stem:
     - `SE.wolf` → `Data/SE/`
     - `BGM.wolf` → `Data/BGM/`
     - `Graphic.wolf` → `Data/Graphic/`
3. **Multi-Archive Mounting:** Multiple `.wolf` archives can sit side by side in the game directory. EasyWolf mounts all of them into a unified virtual directory tree.

> [!NOTE]
> **Authoring Boundaries for `.wolf` Archives:**
> EasyWolf's `wolf-parsers` and VFS mount and stream existing `.wolf` archives natively, but EasyWolf intentionally does *not* provide a CLI tool to author proprietary `.wolf` archives. To author encrypted `.wolf` packages, use the official WOLF RPG Editor's built-in *Create Package Data* tool (`Editor.exe`). For native cross-platform and web distribution, EasyWolf provides streaming-optimized `.zip` archives (`tools/zip_game.py`) and staged loose asset directories.

---

## Asset Directory Layout & Organization

When preparing an EasyWolf game for distribution, you can organize assets using either of two layouts:

<div class="platform-tabs" data-sync="asset-layout">
  <div class="tab-buttons">
    <button class="tab-btn active" data-tab="unpacked">Unpacked Loose Layout</button>
    <button class="tab-btn" data-tab="packed">Packaged .wolf Layout</button>
  </div>
  <div class="tab-content active" data-tab="unpacked">
    <p><strong>Unpacked Loose Asset Layout:</strong></p>
    <pre><code class="language-text">MyGame/
├── Game.exe / Game   # EasyWolf executable
├── Game.ini          # Game configuration defaults
└── Data/             # Raw game data folder
    ├── BasicData/    # Game.dat, System.dat, database files (.dat/.project)
    ├── BGM/          # Background music (.ogg, .mp3, .mid)
    ├── SE/           # Sound effects (.wav, .ogg)
    ├── Graphic/      # Spritesheets, portraits, window skins (.png)
    └── MapData/      # Map files (.mps) and MapTree.dat</code></pre>
    <p><strong>Use Cases:</strong> Ideal during game development, modding, translation authoring, or continuous iteration where files change frequently.</p>
  </div>
  <div class="tab-content" data-tab="packed">
    <p><strong>Packaged Container Layout:</strong></p>
    <pre><code class="language-text">MyGame/
├── Game.exe / Game   # EasyWolf executable
├── Game.ini          # Game configuration defaults
└── Data/
    ├── BasicData/    # Core system databases (or bundled in Data.wolf)
    ├── Data.wolf     # Root assets package
    ├── Graphic.wolf  # Sprites and tilesets (mounted at Data/Graphic/)
    ├── BGM.wolf      # Music package (mounted at Data/BGM/)
    └── SE.wolf       # Sound effects package (mounted at Data/SE/)</code></pre>
    <p><strong>Use Cases:</strong> Ideal for compact releases, protecting original assets, or distributing games across app stores.</p>
  </div>
</div>

---

## Storage Layout & Loading Speed

How a game is stored directly affects **launch time**, **RAM footprint**, and **in-game asset loading speed**:

| Storage / Packaging Layout | Startup Speed | RAM Usage | Runtime Read Speed | Platform Support |
| :--- | :--- | :--- | :--- | :--- |
| **Game folder (loose files)** | **Fastest** | **Lowest** | **Fastest** — direct `std::fs::read` from the OS page cache with zero decompression overhead. | Desktop, Android, Web (folder drop) |
| **Game folder (with `.wolf` packages)** | **Fast** — reads only each `.wolf` file table at launch. | **Low** — `.wolf` containers stay on disk and stream requested entries via `FileSource`. | **Fast** — seeks to and decodes only the requested `.wolf` entry in RAM. | Desktop, Android, Web (folder drop) |
| **`.zip` (loose files inside)** | **Fast** — reads only the ZIP central directory (`ZipFiles`). | **Low** — only the directory index stays resident. | **Fast (`Stored`) / Good (`Deflate`)** — `Stored` entries read directly; `Deflate` entries inflate on CPU per read (no per-file cache in `ZipFiles`). | Desktop, Android (`EasyWolf/Games/`), Web (`?stream=` & drop) |
| **`.zip` (containing `.wolf` packages)** | **Slower** — `.wolf` containers inside a `.zip` cannot stream by byte range, so each `.wolf` file is loaded whole into RAM at launch. | **Higher** — holds the full `.wolf` package bytes in RAM. | **Fast** once loaded — `.wolf` entries are served from memory. | Desktop, Android (`EasyWolf/Games/`), Web (`?stream=` & drop) |
| **`.7z` / `.rar` (solid archives)** | **Slowest** — must read the entire archive and decode all game files into RAM at launch. | **Highest** — holds the full unpacked game in `MemoryFiles` RAM (plus the archive buffer while opening). | **Fast** once loaded — all assets live in RAM. | Desktop CLI / exe drop & Web drop only *(must be unpacked first on Android & Desktop Shelf)* |

### How to Pack & Run Games for Maximum Speed

- **For Desktop & Android players (fastest overall):** Extract downloaded `.zip`, `.7z`, or `.rar` archives into a regular game folder. Keeping `.wolf` packages directly inside a game folder (rather than inside a `.zip`) lets EasyWolf stream entries from disk instead of loading entire `.wolf` containers into RAM at launch.
- **When distributing a single `.zip` for direct play:**
  - If your game uses loose files (`Data/`), a `.zip` opens quickly with minimal RAM. Packing media assets (`.png`, `.ogg`, `.mp3`) with **`ZIP_STORED`** (uncompressed) eliminates per-read `Deflate` CPU work while keeping database/map files (`.dat`, `.mps`) `Deflate`-compressed.
  - Avoid shipping large `.wolf` containers *inside* a `.zip` if fast launch and low RAM are priorities—prefer an extracted folder distribution or loose files inside the `.zip`.
- **For Web HTTP Streaming (`?stream=`):** Loose files inside `game.zip` (generated by `tools/zip_game.py`) enable true 3-tier HTTP `Range` streaming so the game boots after downloading only ~2%–5% of the archive. If `Data/` contains `.wolf` packages, the browser fetches those `.wolf` packages whole during Tier 1 before frame 0.
- **Avoid `.7z` and `.rar` for direct playback:** Use `.7z` or `.rar` only for compact downloads that players will extract to a folder. Unencrypted, non-split `.7z`/`.rar` files can be launched directly via `wolf-desktop` CLI or Web drag-and-drop, but they incur a full-archive decode into RAM at startup and are not playable unextracted on Android or from the Desktop Console Shelf.

---

## Web Streaming ZIP Packaging (tools/zip_game.py)

For WebAssembly, mobile web, and cloud deployment, EasyWolf provides `tools/zip_game.py` to bundle games into streaming-optimized ZIP archives:

```bash
# Package game Data directory into a streaming web archive
python3 tools/zip_game.py path/to/MyGame/Data dist/web/game.zip

# Test streaming locally with HTTP Range header support
python3 tools/range_server.py --directory dist/web --port 8080
```

### Packaging Workflow & Idempotency

1. **Virtual Root Guarantee:** Files are placed strictly under `Data/` inside the ZIP archive. When loaded in the web player via `?stream=game.zip`, the virtual filesystem mounts `Data/` at the root automatically.
2. **Nested Archive Preservation:** Sibling `.wolf` packages within `Data/` are packed uncompressed (`ZIP_STORED`). The web runtime fetches them whole in Tier 1 and mounts them in memory.
3. **Timestamp Verification:** The script stores the absolute source directory path in the ZIP archive comment. On repeat runs, if the target ZIP is newer than all source files, packaging completes in **0.01 seconds** with zero disk I/O.

---

## Tiered Streaming Architecture (WebAssembly)

When playing in a web browser, EasyWolf achieves instant startup (under 2 seconds) by splitting loose-file asset requests into three distinct dependency tiers (`crates/wolf-host/src/streaming.rs`):

| Tier Level | Asset Category | Files & Dependencies | Loading Strategy |
| :--- | :--- | :--- | :--- |
| **Tier 1: Core Boot** | System Databases & Containers | `Game.dat`, `System.dat`, `SysDataBase.dat/.project`, `DataBase.dat/.project`, `CDataBase.dat/.project`, `TileSetData.dat`, `CommonEvent.dat`, and any `.wolf` containers | **Synchronous Upfront Fetch:** Mandatory payload requested before rendering frame 0. |
| **Tier 2: Initial Scene** | Starting Map & Viewport | Starting map (`Map001.mps`), player character spritesheets, tileset textures, window skins, title screen images, and startup BGM | **Predictive Scene Fetch:** Downloaded while the title screen or intro cutscene initializes. |
| **Tier 3: On-Demand** | Late Game & Transient Assets | Late-game maps, sound effects (`SE/`), battle animations, character portraits, and cutscene CGs | **Lazy HTTP Range Fetch:** Retrieved asynchronously over HTTP 206 as events fire. |

> [!NOTE]
> Individual loose files inside `game.zip` are fetched on demand via HTTP `Range: bytes=start-end` requests so the browser never downloads the full archive upfront. However, `.wolf` packages inside `game.zip` (`Data.wolf`, `SE.wolf`, etc.) are fetched whole in Tier 1 and read in memory—for the fastest web boot times, package loose `Data/` assets into `game.zip` rather than wrapping large `.wolf` containers inside it.

---

## Package Passphrases & Protected Games

EasyWolf reads games packaged by the editor in memory. It ships the editor's standard runtime parameters and no keys or passphrases chosen by a game's creator, and it handles custom-passphrased, Pro-protected, and opted-out games as follows:

### 1. Creator-Supplied Passphrases (`--game-passphrase`)

If a game's creator distributed a custom passphrase for a standard packaged game, pass it across any platform frontend:

**Desktop (CLI / Environment):**
```bash
# Pass creator-provided passphrase in hexadecimal via CLI flag
wolf-desktop MyGame.zip --game-passphrase "00010203"

# Or via environment variable
export EASYWOLF_GAME_PASSPHRASE="00010203"
wolf-desktop path/to/MyGame/
```

**Android (`game-passphrase.txt`):**
Place the hexadecimal passphrase in `game-passphrase.txt` inside the app's external or internal files directory.

**Web (Browser Prompt):**
When a custom-passphrased game is loaded in the web player, the browser prompts for the passphrase and keeps it locally on your device.

### 2. Optional Local `keys.toml` (Additive Extension)

Out of the box EasyWolf opens standard, uncustomized packages with the editor's default runtime framing parameters, which `wolf-parsers` compiles in through the **`default-framing`** Cargo feature (on by default). A `keys.toml` is an *optional extension* for future or custom framing profiles: it lists extra candidates the archive reader may try, **in addition to** the built-in ones. It never replaces or removes a built-in candidate, EasyWolf ships no `keys.toml`, and a game that opens without one needs none.

| Platform | How to supply it |
| :--- | :--- |
| **Desktop** | `--keys-file <PATH>` or `EASYWOLF_KEYS_FILE`. A `keys.toml` found next to the executable, in the game's folder (or the folder an archive sits in), or in the OS config directory (`$XDG_CONFIG_HOME/easywolf/keys.toml` or `~/.config/easywolf/keys.toml` on Linux, `%APPDATA%\EasyWolf\keys.toml` on Windows, `~/Library/Application Support/EasyWolf/keys.toml` on macOS) is added automatically, and an explicit file is added on top of those. An explicit path must exist and be valid, or startup stops with an error; a missing auto-discovered file is ignored, and an invalid one is skipped with a warning. |
| **Android** | Place `keys.toml` beside `game-passphrase.txt` in the app's files directory. An invalid file produces a warning and startup continues. |
| **Web** | Drop `keys.toml` on the drop zone, or paste it into the "Archive keys (optional)" panel and press Import. It is kept in your browser's `localStorage` only and is never uploaded. |

The file is a small subset of TOML: `#` comments, `name = ["hex", ...]` lists, and one `[v8_legacy_seeds]` section. A hexadecimal value is a quoted string of byte pairs; spaces, colons, and a `0x` prefix are ignored. This example uses placeholder bytes only:

```toml
# keys.toml (placeholder bytes for illustration)
v3_v6_candidates = ["00 01 02 03"]
v8_350_salts = ["00 01 02"]

[v8_legacy_seeds]
v300 = ["00 01 02 03 04 05 06 07"]
```

| Name | Value | Used for |
| :--- | :--- | :--- |
| `v3_v6_candidates` | hex, any length | classic v3 and v6 archives |
| `v8_331_keys` | hex, 53 bytes | v8 archives of crypt version `0x14B` |
| `v8_350_salts` | hex, 3 bytes | v8 archives of crypt version `0x15E` |
| `v8_legacy_seeds.v2`, `.v300`, `.v314` | hex, any length | older v8 archives (crypt versions `0x000`, `0x12C`, `0x13A`) |
| `v8_legacy_seeds.chacha` | `{ key = "32 bytes", nonce = "12 bytes" }` | v8 archives of crypt version `0x064` |

A parse error names the line and the field, and never repeats the bytes written there. The contents stay in memory on your device.

To build `wolf-parsers` without the compiled-in standard framing parameters (an empty candidate list that only a `keys.toml` fills), see [Building EasyWolf from Source](../tutorials/building_from_source.md#parser-feature-default-framing).

### 3. Pro Protection and `.wolfx` Files

Games packaged with **WOLF RPG Editor Pro** protection are intentionally unsupported. EasyWolf contains no Pro decryption or bypass logic. The rule has two branches:

| Case | What EasyWolf does |
| :--- | :--- |
| **Keyless wrapped fonts** (`.ttf.wolfx`, `.otf.wolfx`, `.ttc.wolfx`) in an otherwise unprotected game | Decoded strictly in volatile RAM for typography rendering (never written to disk; validated to be an SFNT/TTC font header, with fallback if invalid or built without `default-framing`), so the game renders its intended font and stays playable. |
| **Any other `.wolfx` file**, or a Pro-protected package or data header | Playback halts immediately with the refusal message below: before the game boots when the protection is found at open time, or when the engine first asks for the file at runtime. |

```text
This game uses WOLF RPG Editor Pro protection, which EasyWolf does not support.
```

A game that carries no protected data other than wrapped fonts plays normally.

### 4. Games Opted Out by Their Developers

A developer or rights holder can ask that a game not be played with EasyWolf (see `LEGAL.md` in the repository root for how). The player's built-in refusal list holds only SHA-256 hashes: of the title in `Game.dat` (trimmed UTF-8) or of the bytes of `Game.dat`, and never a readable title. A matching game stops with:

```text
The developer of this game has asked that it not be played with EasyWolf.
```

---

## Supported Asset Media Formats

EasyWolf handles standard asset formats natively across all desktop, mobile, and web targets:

| Category | Formats | Processing & Engine Invariants |
| :--- | :--- | :--- |
| **Graphics** | PNG, BMP, JPEG | • Alpha channels supported natively.<br>• Automatic color-key transparency for 24-bit RGB using the top-left pixel or magenta `RGB(255, 0, 255)`.<br>• Scaled via nearest-neighbor or bilinear filtering in `wolf-render`. |
| **Audio (BGM/BGS)** | Ogg Vorbis, MP3, WAV | • **Sample-Accurate Looping:** Vorbis comment tags (`<LOOPSTART>`, `<LOOPLENGTH>`) and ID3v2 `COMM` frames parsed seamlessly.<br>• **LRU Audio Cache:** Pre-decoded into `Arc<[f32]>` audio buffers with an LRU capacity of `BGM_CACHE_LIMIT = 4`. |
| **MIDI Music** | `.mid`, `.midi` | • Real-time synthesis via pure-Rust `rustysynth`.<br>• Rendered using statically embedded or user-supplied SoundFont banks (`.sf2`). |
| **Data & Scripts** | `.dat`, `.mps`, `.project` | • Strongly-typed zero-copy binary parsing via `wolf-parsers`.<br>• Automatic encoding detection between Japanese Shift-JIS (`CP932`) and UTF-8 (`0x55` mode byte). |
