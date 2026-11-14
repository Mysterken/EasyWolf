# Authoring & Packaging Overlay Mods

A step-by-step technical guide for mod authors, translators, and content creators on how to build, test, and distribute non-destructive overlay packages for EasyWolf.

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#delta-modding-philosophy">Delta Modding Philosophy</a></li>
    <li><a href="#recognized-data-directories">Recognized Data Directories</a></li>
    <li><a href="#archive-packaging-layouts">Archive Packaging Layouts</a></li>
    <li><a href="#packaging-recipes">Packaging Recipes</a></li>
    <li><a href="#testing-your-mod-locally">Testing Your Mod Locally</a></li>
    <li><a href="#distribution-checklist">Distribution Checklist</a></li>
  </ul>
</details>

> [!NOTE]
> **Looking for player-facing patch management?**
> If you are a player looking to install, toggle, or reorder patches using the Launcher GUI or `patches.txt`, see the [Game Patches, Mod Overlays & SoundFonts Guide](game_patches.md).

---

## Delta Modding Philosophy

Traditional WOLF RPG Editor mods often distributed entire game folders or patched `.wolf` archives, forcing players to download hundreds of megabytes of identical data.

EasyWolf uses a **delta modding model**: your package only needs to contain the exact files you created or edited. Unmodified assets (such as music, sound effects, or maps) remain untouched and are loaded dynamically from the player's base game files.

### Common Delta Examples

- **Dialogue & Database Localizations:** Include only translated database files (`BasicData/DataBase.dat`, `BasicData/Game.dat`) and translated map files (`MapData/*.mps`).
- **Art & Portrait Overhauls:** Include only the new or updated illustrations in `Picture/` and `Graphic/`.
- **Custom Soundtrack Remasters:** Include only replacement `.ogg` or `.mp3` tracks in `BGM/` and `SE/`.
- **Script Bug Fixes:** Include only the specific corrected map files (`MapData/Map042.mps`) or common event blocks (`BasicData/CommonEvent.dat`).

---

## Recognized Data Directories

When EasyWolf's importer (`PatchStore::import`) processes a mod archive, it automatically verifies and extracts files matching the standard WOLF RPG Editor `Data/` layout:

| Directory | Typical Contents & Mod Types |
| :--- | :--- |
| `BasicData/` | `Game.dat` (title/system), `DataBase.dat` (system/user tables), `CommonEvent.dat` |
| `MapData/` | Map bytecode files (`Map*.mps`) and map hierarchy tree (`MapTree.dat`) |
| `Picture/` | Story event CGs, dialogue character busts, and UI cut-ins |
| `Graphic/` | Titles, battle backgrounds, and system artwork |
| `CharaChip/` | 4-direction / 8-direction walking character spritesheets |
| `MapChip/` | 16px and 32px autotile and map tile graphics |
| `SystemFile/` | System window skins, title logo graphics, and cursor pointers |
| `BGM/` & `SE/` | Background music (`.ogg`, `.mp3`, `.mid`) and sound effects (`.wav`, `.ogg`) |

---

## Archive Packaging Layouts

When distributing your mod to players as a `.zip` archive, EasyWolf supports two standard packaging structures:

### Layout A: Flat Root Layout (Recommended)
Files are placed directly at the root of the `.zip` archive matching the recognized subdirectories:

```text
MyMod_v1.0.zip
├── Picture/
│   ├── hero_portrait.png
│   └── cg_event01.png
├── MapData/
│   └── Map001.mps
└── Readme.txt              # Optional author documentation
```

### Layout B: Data/ Wrapper Layout
Files are enclosed within a top-level `Data/` directory:

```text
MyMod_v1.0.zip
├── Data/
│   ├── BasicData/
│   │   └── DataBase.dat
│   └── Picture/
│       └── title_screen.png
└── Readme.txt
```

> [!TIP]
> EasyWolf's importer automatically detects either layout, strips any wrapper directory, and extracts only the recognized asset subdirectories into the library patch store.

---

## Packaging Recipes

You can package your mod archive using standard command-line tools:

<div class="platform-tabs" data-sync="mod-packaging">
  <div class="tab-buttons">
    <button class="tab-btn active" data-tab="bash">🐧 Linux / macOS</button>
    <button class="tab-btn" data-tab="powershell">🪟 Windows PowerShell</button>
    <button class="tab-btn" data-tab="python">🐍 Python (Cross-Platform)</button>
  </div>
  <div class="tab-content active" data-tab="bash">
    <p><strong>Package using standard <code>zip</code>:</strong></p>
    <pre><code class="language-bash"># Navigate to your mod files folder
cd path/to/MyModSource/
# Create a clean release archive excluding OS metadata
zip -r ../MyMod_v1.0.zip Picture/ MapData/ -x "*.DS_Store" "*Thumbs.db"</code></pre>
  </div>
  <div class="tab-content" data-tab="powershell">
    <p><strong>Package using PowerShell <code>Compress-Archive</code>:</strong></p>
    <pre><code class="language-powershell"># Compress mod folders into release zip
Compress-Archive -Path "Picture", "MapData", "Readme.txt" -DestinationPath "MyMod_v1.0.zip" -Force</code></pre>
  </div>
  <div class="tab-content" data-tab="python">
    <p><strong>Package using Python <code>zipfile</code>:</strong></p>
    <pre><code class="language-bash">python3 -m zipfile -c ../MyMod_v1.0.zip Picture/ MapData/ Readme.txt</code></pre>
  </div>
</div>

---

## Testing Your Mod Locally

Before distributing your mod, verify it using either of these testing methods:

### Method 1: Interactive Import in the Launcher GUI
1. Open the EasyWolf launcher.
2. On your target game's card, tap the **Patches** row.
3. Tap **+ Add Patch** → **Add Patch File** and select your generated `MyMod_v1.0.zip`.
4. Ensure the toggle switch is ON, launch the game, and verify your changes.

### Method 2: Direct Loose-File Override (Rapid Iteration)
For live asset editing without zipping:
1. Place your edited files directly into your standalone game's `Data/` folder (e.g. `MyGame/Data/Picture/hero.png`).
2. Run `wolf-desktop path/to/MyGame`.
3. Loose files on disk always take instant priority over packaged `.wolf` archives.

---

## Distribution Checklist

Before releasing your mod to the community:

- [ ] **Delta Only:** Ensure no unmodified game files or duplicate archives are bundled.
- [ ] **Clean Metadata:** Strip OS debris (`.DS_Store`, `Thumbs.db`, `desktop.ini`).
- [ ] **Relative Paths:** Ensure all image and audio paths match the casing used in the original game's event bytecode.
- [ ] **Include Companion Documentation:** Include a `Readme.txt` noting the mod version, changelog, and any recommended load order when used alongside other community mods.
