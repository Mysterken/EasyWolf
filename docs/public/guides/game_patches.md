# Game Patches, Mod Overlays & SoundFonts

Apply translations, custom graphics, audio remasters, gameplay fixes, and custom MIDI SoundFonts (`.sf2`) without modifying original game files. For deeper guides, see [Authoring & Packaging Overlay Mods](patches_overlays.md), [Font Overrides & Glyph Metrics](patches_fonts.md), and [Custom MIDI SoundFonts](patches_soundfonts.md).

## The Overlay Patching Concept

In original WOLF RPG Editor titles on Windows, applying a fan patch (such as an English translation or graphic mod) typically required overwriting the original Japanese `.dat` databases or extracting and replacing files inside `Data.wolf`. This destructive process risked unrecoverable file corruption, broke game updates, and made toggling mods impossible.

EasyWolf solves this with a **Layered Virtual File System**:
- **Base Layer (Read-Only):** The original game files, whether distributed as loose files in `Data/` or packed inside encrypted `.wolf` archives (`Data.wolf`, `Graphic.wolf`).
- **Overlay Layers (Higher Priority):** Isolated folders holding only the modified or replacement files.
- **Non-Destructive & Instant:** Switching a patch off or deleting its folder immediately restores the original vanilla game state without touching the base files.

```mermaid
flowchart TD
    Req["VFS File Request<br/>e.g. 'Picture/hero.png'"] --> L1{"Exists in Patch Layer 1<br/>(e.g. Graphic Mod)?"}
    L1 -- Yes --> Ret1["Return Patched File<br/>(Topmost Layer Wins)"]
    L1 -- No --> L2{"Exists in Patch Layer 2<br/>(e.g. English Translation)?"}
    L2 -- Yes --> Ret2["Return Translated File"]
    L2 -- No --> Base["Read from Base Game<br/>(Data/ or Data.wolf)"]
```

## Types of Patches & Mod Use Cases

The overlay patching pipeline is completely format-agnostic. Any file that can live inside a game's `Data/` folder can be packaged as a patch:

| Patch Category | Replaced Files & Folders | Description & Use Cases |
| :--- | :--- | :--- |
| **Language Translations** | `BasicData/*.dat`<br>`MapData/*.mps` | Replaces dialogue, item names, and database entries with English, Spanish, Chinese, or other community localizations without modifying original game files. |
| **Art & Illustration Overhauls** | `Picture/*` | Updates character portraits, event illustrations, cutscenes, and promotional art. |
| **Graphics & UI Overhauls** | `CharaChip/*`<br>`MapChip/*`<br>`SystemFile/*` | Replaces pixel sprites, tilesets, or system window frames with modern or high-resolution texture remakes. |
| **Audio Remasters & Voice Packs** | `BGM/*`<br>`SE/*` | Replaces standard 22 kHz audio with high-fidelity Vorbis/MP3 recordings or adds fan-voiced dialogue tracks. |
| **Gameplay Rebalance & Bug Fixes** | `MapData/*.mps`<br>`BasicData/CommonEvent.dat` | Fixes broken event triggers, rebalances combat formulas, or adds quality-of-life fast-travel events. |

## How Patches Are Handled (GUI vs. Manual)

EasyWolf supports patch management both interactively through the Launcher GUI and manually via the filesystem:

<div class="platform-tabs" data-sync="patch-management">
  <div class="tab-buttons">
    <button class="tab-btn active" data-tab="gui">Launcher GUI</button>
    <button class="tab-btn" data-tab="manual">Patch Store Format (Android)</button>
    <button class="tab-btn" data-tab="loose">Loose File Overrides (Desktop &amp; Android)</button>
  </div>
  <div class="tab-content active" data-tab="gui">
    <p><strong>Interactive Patch Management in the Launcher:</strong></p>
    <ol>
      <li><strong>Open the Patches Tab:</strong> On the launcher game shelf, open a game's sheet and tap the <strong>Patches</strong> tab (it shows how many there are, e.g. <em>"Patches 2"</em>). A large computer window shows the patches beside the saves.</li>
      <li><strong>Add a Patch:</strong> Tap <strong>Add patch</strong> and choose between:
        <ul>
          <li><strong>Patch folder:</strong> Select an uncompressed folder of patch files.</li>
          <li><strong>Zip file:</strong> Select a <code>.zip</code>, <code>.7z</code>, or <code>.rar</code> archive containing the patch files.</li>
        </ul>
        The importer automatically detects files destined for <code>Data/</code> (even if nested inside a <code>Data/</code> wrapper), copies them atomically into the library store, and assigns a clean display name.
      </li>
      <li><strong>Toggle On/Off:</strong> Use the toggle switch beside any patch to enable or disable it instantly. Disabled patches remain stored on disk without loading into the game.</li>
      <li><strong>Reorder Layer Priority:</strong> Open a patch's three dots and choose <strong>Move up</strong> or <strong>Move down</strong>. The patch at the top of the list takes priority when two patches contain the same file.</li>
      <li><strong>Remove &amp; Reset:</strong> Choose <strong>Remove</strong> from a patch's three dots, or tap <strong>Reset to original</strong> (<strong>Reset</strong> beside the saves on a computer) to turn all patches off.</li>
      <li><strong>Sort Library (Android):</strong> Sort your game library by <strong>Most Patches</strong> to quickly find your heavily customized games.</li>
    </ol>
  </div>
  <div class="tab-content" data-tab="manual">
    <p><strong>Manual File Organization in the Library Store:</strong></p>
    <p>Patches belong to the library store rather than inside the game's installation folder:</p>
    <ul>
      <li><strong>Android:</strong> Managed on the <strong>Patches</strong> tab of the game's sheet in the launcher (stored in internal app storage under <code>Patches/&lt;game-slug&gt;/</code>). On Windows, Linux and macOS the library's game sheet works the same way; its patches apply when you play the game from the library.</li>
    </ul>
    <p><strong>Directory Structure inside <code>&lt;patches-root&gt;/&lt;game-slug&gt;/</code>:</strong></p>
    <pre><code class="language-text">&lt;patches-root&gt;/&lt;game-slug&gt;/
├── patches.txt                     # Active patch registry and layer order
├── graphics_mod/                   # Patch folder (ID: graphics_mod)
│   └── Picture/
│       └── hero_portrait.png       # Replacement high-res artwork
└── translation/                    # Patch folder (ID: translation)
    ├── BasicData/
    │   └── DataBase.dat            # Translated database
    └── MapData/
        └── Map001.mps              # Translated map dialogue</code></pre>
    <p><strong>Configuring <code>patches.txt</code>:</strong></p>
    <p>Beside the patch folders, <code>patches.txt</code> defines active states and priority. Each line follows the tab-delimited format:</p>
    <pre><code class="language-text">patch=&lt;on|off&gt;\t&lt;patch-id&gt;\t&lt;Display Name&gt;</code></pre>
    <p><strong>Example <code>patches.txt</code>:</strong></p>
    <pre><code class="language-text">patch=on	graphics_mod	High-Resolution Portraits
patch=on	translation	English Community Translation
patch=off	hd_textures	Experimental HD Sprites</code></pre>
    <p><em>Invariants:</em> Lines are evaluated in file order: the first line is the topmost layer. Invalid or corrupted lines are safely skipped.</p>
  </div>
  <div class="tab-content" data-tab="loose">
    <p><strong>Direct Loose-File Overrides (Standalone Desktop):</strong></p>
    <p>When launching standalone uncompressed games directly with <code>wolf-desktop path/to/MyGame</code>, you can override packaged assets without creating a library patch entry:</p>
    <pre><code class="language-text">MyGame/
├── Game.exe / wolf-desktop
├── Data/
│   ├── Data.wolf                   # Packed original game archive
│   └── Picture/
│       └── hero.png                # Loose file takes instant priority over Data.wolf!</code></pre>
    <p>EasyWolf's VFS checks for loose files on disk inside <code>Data/</code> before querying container packages. Dropping any loose file beside or inside <code>Data/</code> immediately overrides the corresponding asset inside <code>Data.wolf</code>.</p>
  </div>
</div>

## Patch Layer Precedence & Resolution Stack

When EasyWolf starts a game session via `PatchStore::with_patches`, it stacks all enabled patches into a single `LayeredFiles` virtual filesystem:

```mermaid
flowchart TD
    L1["Layer 1 (Highest Priority): Graphic Mod<br/>Picture/hero_portrait.png"]
    L2["Layer 2 (Medium Priority): English Translation<br/>BasicData/Game.dat, MapData/*.mps"]
    L3["Layer 3 (Base Game Files): Data/ or Data.wolf<br/>Original music, sounds, tilesets"]
    L1 --> L2
    L2 --> L3
```

1. **Topmost File Wins:** If both the Graphic Mod and the English Translation provide a file with the same path, the file from Layer 1 is loaded.
2. **Case-Insensitive Resolution:** WOLF RPG Editor titles expect Windows case-insensitive filesystem semantics. `LayeredFiles` normalizes all paths to lowercase for lookup while preserving the highest layer's on-disk spelling.
3. **Zero Leaks on Missing Files:** If a requested file does not exist in any overlay layer, the request falls through seamlessly to the base game packages.

## How SoundFonts Are Handled

WOLF RPG Editor titles frequently utilize Standard MIDI (`.mid`) files for background music. Because macOS, Linux, and Android lack the proprietary Windows *Microsoft GS Wavetable Synth*, EasyWolf includes a pure-Rust MIDI synthesis pipeline powered by `rustysynth`:

- **Dedicated Synthesizer Thread:** MIDI rendering runs on its own background thread decoupled from the 60 UPS Event VM using lock-free block rings (`crates/wolf-host/src/block_ring.rs`). Intense map animations or CPU loads never cause audio crackle or dropped audio frames.
- **Embedded General MIDI Default:** Desktop, web, and mobile builds embed **microGM** by Bruno Lopez (2.6 MB, WTFPL 2.0), providing authentic 128-instrument General MIDI playback out of the box with zero external files.

### 1. In Android Settings (`Back` / Three-Finger Swipe Down)

On Android, you can switch SoundFonts in Settings:
1. Open **Settings → Audio**.
2. Under **SoundFont**, choose **Built-in (microGM)** or **Custom File** to import any General MIDI `.sf2` bank (such as `FluidR3_GM.sf2`, `SC-55.sf2`, or `SGM-V2.01.sf2`).
3. Your selection persists in `settings.ini` as `soundfont=builtin` or `soundfont=file:<name>.sf2` (plain filename inside EasyWolf's SoundFonts folder, not a directory path).

### 2. Desktop & Environment Configuration

On desktop (`wolf-desktop`), SoundFont discovery checks these sources in priority order:

1. **Environment Variable:** `export EASYWOLF_SOUNDFONT=/path/to/custom.sf2` (takes absolute precedence).
2. **Game Root Folder:** A file named `soundfont.sf2` (or the first `.sf2` alphabetically) located directly in the game folder beside `Game.exe`.
3. **Data Directory:** A `.sf2` file placed inside the `Data/` folder.
4. **Linux System SoundBanks:** Automatic fallback to system-installed packages:
   - `/usr/share/sounds/sf2/FluidR3_GM.sf2`
   - `/usr/share/sounds/sf2/default-GM.sf2`
   - `/usr/share/soundfonts/default.sf2`
5. **Embedded Fallback:** If no custom SoundFont is found, or if a chosen `.sf2` file fails to parse, EasyWolf falls back gracefully to the embedded SoundFont so background music is never lost.
