# Browser & Web Player Quickstart

The EasyWolf Web Player packages the complete WOLF RPG Editor runtime into a single, highly-optimized WebAssembly binary. It provides a zero-installation gaming environment in any modern desktop or mobile browser with deterministic software rasterization, embedded SoundFont MIDI synthesis, and persistent save storage.

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#step-1-open-the-web-player">Step 1: Open the Web Player</a></li>
    <li><a href="#step-2-load-your-game-files">Step 2: Load Your Game Files</a></li>
    <li><a href="#step-3--in-game-controls--hotkeys">Step 3: In-Game Controls & Hotkeys</a></li>
    <li><a href="#step-4--save-persistence--offline-play">Step 4: Save Persistence & Offline Play</a></li>
    <li><a href="#troubleshooting-web-playback">Troubleshooting Web Playback</a></li>
    <li><a href="#architecture--internals">Architecture & Internals</a></li>
  </ul>
</details>

## Step 1: Open the Web Player

The easiest way to play is through our hosted WebAssembly player, which requires zero build tools or dependencies:

<div class="feature-card" style="margin: 20px 0; border-left: 3px solid #ff7043;">
  <div class="feature-card-title">🚀 Launch Online Web Player</div>
  <div class="feature-card-desc">
    Open the <a href="../play/index.html"><strong>Live Web Player</strong></a> in Chrome, Firefox, Safari, or Edge. The player runs entirely in client-side memory using WebGL2 and Web Audio.
  </div>
</div>

> [!TIP]
> **Developing or Testing Locally?**
> If you are working with local engine builds or testing offline, run `just drop` from your terminal to launch a local development server on `http://127.0.0.1:8080/`. To publish a game as its own web build, see [Package Your Game](package_your_game.md): the desktop app writes the whole page, `game.zip` included.

---

## Step 2: Load Your Game Files

When you open the Web Player, you can load your game in three ways:

1. **Drag and Drop an Archive (Recommended):** Drag any unencrypted, single-volume `.zip`, `.7z`, or `.rar` archive containing your game's `Data/` folder onto the player window. The engine mounts an in-memory virtual filesystem and begins execution immediately (`.7z` and `.rar` decode the entire archive into browser RAM at startup, whereas `.zip` avoids solid decompression).
2. **Drag and Drop an Uncompressed Game Folder:** Drag your game folder directly onto the canvas. Modern desktop browsers index the folder hierarchy without uploading files, keeping startup fast and memory usage low.
3. **HTTP Byte-Range Streaming:** When games are packaged as a web build (`wolf-desktop --pack --targets web`, or `tools/zip_game.py` from a source checkout) and hosted on an HTTP server supporting byte ranges, the player streams loose assets on demand, starting in under 2 seconds. (See [Storage Layout & Loading Speed](../guides/packaging_assets.md#storage-layout--loading-speed) for `.wolf` container trade-offs.)

> [!NOTE]
> All drag-and-drop game files and save data are processed entirely within your browser's local sandbox memory. Zero game assets or saves are ever uploaded to a remote server.

---

## Step 3: In-Game Controls & Hotkeys

The Web Player includes responsive controls tailored for desktop keyboards, physical gamepads, and mobile touchscreens:

| Action | Keyboard | Touch Overlay | Gamepad |
| :--- | :--- | :--- | :--- |
| **Move** | <kbd>▲</kbd> <kbd>▼</kbd> <kbd>◄</kbd> <kbd>►</kbd> / <kbd>Num 8</kbd> <kbd>Num 4</kbd> <kbd>Num 2</kbd> <kbd>Num 6</kbd> | Virtual D-Pad (bottom-left) | D-Pad / Left Stick |
| **Confirm / Action** | <kbd>Z</kbd> / <kbd>Enter</kbd> / <kbd>Space</kbd> | <kbd>Z</kbd> Button (bottom-right) | <kbd>A</kbd> Button |
| **Cancel / Menu** | <kbd>X</kbd> / <kbd>Esc</kbd> / <kbd>Backspace</kbd> | <kbd>X</kbd> Button (bottom-right) | <kbd>B</kbd> Button |
| **Sub Key (Dash / Turn)** | <kbd>C</kbd> / <kbd>Shift</kbd> | <kbd>C</kbd> Button (bottom-right) | <kbd>X</kbd> Button |

### In-Game Player Hotkeys

| Hotkey | Category | Function |
| :--- | :--- | :--- |
| <kbd>F2</kbd> | Settings | Open and close the in-game Settings modal (Audio volume, SoundFonts, Controls) |
| <kbd>F4</kbd> | Display | Cycle window scaling factor (1x, 2x, 3x, fit) |
| <kbd>F11</kbd> | Display | Toggle browser fullscreen mode |
| <kbd>F12</kbd> | System | Soft reset to title screen |
| <kbd>F1</kbd> | Telemetry | Toggle in-game Diagnostics HUD |

> [!NOTE]
> For advanced telemetry, picture slot debugging (<kbd>F7</kbd>), and variable inspection (<kbd>F9</kbd>), consult the [Diagnostics HUD & Telemetry Reference](../reference/diagnostics_hud.md).

The on-screen touch controls automatically appear on touch-enabled devices and hide when keyboard or physical gamepad input is detected.

On a touch screen, **swipe three fingers down** the game (or the black bars around it) to open the Settings modal without a keyboard. A **two-finger vertical drag** there turns the mouse wheel. **Settings → Touch → Tap-to-Walk Dash** chooses when a tap walk holds <kbd>Sub</kbd> to run: **Off**, **Double-Tap** (the default) or **Auto Far**.

The same page holds **Menu Tap Probing** (on by default: a tap on a menu the game draws itself finds the item under your finger; off, it is a plain Confirm), **Margin Tap to Advance** (on by default: a tap in the black bars advances a message) and **Swipe Sensitivity** (4 mm to 16 mm, default 8 mm: how far a finger drags for one cursor step).

With the on-screen touch gamepad hidden (**Virtual Pad Layout: Off**), **Settings → Touch → Quick Actions** shows a small edge handle that expands a strip with **SET** (Settings), **FF** (Fast-Forward), held **CTRL** (message skip), held **SUB**, and up to four extra keyboard or gamepad keys the game reads.

---

## Step 4: Save Persistence & Offline Play

The Web Player incorporates Progressive Web App (PWA) features for full offline gameplay:

- **IndexedDB Save Storage:** When you save your progress in-game, save states (`Save*.sav`) are committed directly to your browser's persistent IndexedDB storage. Your saves remain safe across browser restarts and tab closures.
- **Exporting & Importing Saves:** To back up your saves or transfer them to the desktop player or Steam, press <kbd>F2</kbd> to open the in-game menu and choose **Export Saves** to download your `.sav` files, or drag existing `Save*.sav` files directly onto the browser canvas to import them.
- **ServiceWorker Caching (`sw.js`):** The included service worker caches the WebAssembly runtime, JavaScript glue, web manifest, and default SoundFont bank (`soundfont.sf2`).
- **Installable Web App:** You can "Install" the Web Player from your browser's address bar to run it as a standalone desktop or mobile application with its own launch icon.

---

## Troubleshooting Web Playback

<div class="feature-grid">
  <div class="feature-card">
    <div class="feature-card-title">🔇 Silent Audio on Launch</div>
    <div class="feature-card-desc">
      Modern browsers block autoplay audio until a user gesture occurs. Click or tap anywhere on the canvas to resume the browser's <code>AudioContext</code>.
    </div>
  </div>
  <div class="feature-card">
    <div class="feature-card-title">⚠️ Range Request Errors (404/206)</div>
    <div class="feature-card-desc">
      If a streamed game fails to load, simply drag and drop the whole <code>.zip</code> file directly onto the browser window. For game publishers hosting streaming web builds, ensure your CDN supports HTTP <code>Range</code> requests (see <a href="../guides/packaging_mobile_web.html">Web PWA Packaging</a>).
    </div>
  </div>
  <div class="feature-card">
    <div class="feature-card-title">📱 Slow Touch Response</div>
    <div class="feature-card-desc">
      Ensure the viewport meta tag is active and browser zoom is at 100%. If running on an older device, enable integer scaling in settings (<kbd>F2</kbd>) to reduce canvas resampling overhead.
    </div>
  </div>
  <div class="feature-card">
    <div class="feature-card-title">💾 Saves Missing in Incognito</div>
    <div class="feature-card-desc">
      Browsers wipe IndexedDB data upon closing private or incognito tabs. Always play in standard browsing mode to preserve your save files.
    </div>
  </div>
</div>

---

## Architecture & Internals

> [!TIP]
> For an exhaustive architectural breakdown of how EasyWolf streams games via HTTP range requests, executes WebGL2/canvas presentation in WebAssembly, synthesizes SoundFonts, and caches assets locally, see our dedicated architectural deep dive:
> - 📖 [wolf-web: Web Runtime & Clever Streaming Architecture](../explanation/internals_web.md)
