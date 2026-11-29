# Native Desktop Player Quickstart

The native desktop runner (`wolf-desktop`) provides a high-performance cross-platform client for Windows, Linux, and macOS. It features hardware-accelerated rendering via `wgpu`, integer-ratio display scaling, plug-and-play gamepad support, and 100% byte-exact save compatibility with official WOLF RPG Editor releases.

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#step-1-download-the-desktop-player">Step 1: Download the Desktop Player</a></li>
    <li><a href="#step-2-launch-your-game">Step 2: Launch Your Game</a></li>
    <li><a href="#step-3-controls-settings--fullscreen">Step 3: Controls, Settings & Fullscreen</a></li>
    <li><a href="#step-4--configuration--save-directories">Step 4: Configuration & Save Directories</a></li>
    <li><a href="#diagnostics--telemetry-overlay">Diagnostics & Telemetry Overlay</a></li>
    <li><a href="#architecture--internals">Architecture & Internals</a></li>
  </ul>
</details>

---

## Step 1: Download the Desktop Player

Download the latest standalone release for your operating system:

<div class="download-grid">
  <a href="https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-windows-x86_64.zip" class="download-btn">
    <div class="download-icon">🪟</div>
    <div class="download-info">
      <span class="download-platform">Windows x86_64</span>
      <span class="download-file">easywolf-windows-x86_64.zip</span>
    </div>
    <span class="download-badge">⬇️ Download</span>
  </a>
  <a href="https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-linux-x86_64.tar.gz" class="download-btn">
    <div class="download-icon">🐧</div>
    <div class="download-info">
      <span class="download-platform">Linux / Steam Deck</span>
      <span class="download-file">easywolf-linux-x86_64.tar.gz</span>
    </div>
    <span class="download-badge">⬇️ Download</span>
  </a>
  <a href="https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-macos-universal.zip" class="download-btn">
    <div class="download-icon">🍎</div>
    <div class="download-info">
      <span class="download-platform">macOS Universal</span>
      <span class="download-file">easywolf-macos-universal.zip</span>
    </div>
    <span class="download-badge">⬇️ Download</span>
  </a>
</div>

*(For release notes, checksums, and older versions, visit **[GitHub Releases](https://github.com/Mysterken/EasyWolf/releases/latest)**).*

> [!TIP]
> **Building from Source:**
> If you are contributing to the engine or prefer compiling with custom toolchain optimizations, follow our [Building EasyWolf from Source](building_from_source.md) tutorial.

---

## Step 2: Launch Your Game

Extract the downloaded archive and launch your game using your platform's method:

### Windows
- **Drag and Drop (Easiest):** Drag your game folder or `.zip` archive directly onto `wolf-desktop.exe` in Windows Explorer.
- **Terminal:**
  ```powershell
  .\wolf-desktop.exe "C:\Path\To\MyGame\"
  ```

### Linux & Steam Deck
- **Terminal:**
  ```bash
  ./wolf-desktop path/to/MyGame/
  ```
- **Steam Deck Gaming Mode:** In SteamOS Desktop Mode, right-click `wolf-desktop` and select **"Add to Steam"**. You can then launch games directly from your Gaming Mode library with native controller support.

### macOS
- **Finder:** Open `wolf-desktop.app` or drag your game folder onto the application bundle.
- **Terminal:**
  ```bash
  ./wolf-desktop /path/to/MyGame/
  ```

### Direct Compressed Archive Playback
From the command line (or by dragging an archive directly onto `wolf-desktop.exe`), you can run unencrypted, single-volume archives without extracting them to disk:
```bash
./wolf-desktop path/to/MyGame.zip
./wolf-desktop path/to/MyGame.7z
./wolf-desktop path/to/MyGame.rar
```

- **`.zip` archives** read only their central directory at launch and inflate loose entries on demand (any `.wolf` packages inside a `.zip` are loaded whole into RAM at launch).
- **`.7z` and `.rar` archives** use solid compression, so `wolf-desktop` reads and decodes the entire game into RAM at startup. From the **Console Shelf** launcher (`Games/` folder), `.zip` archives launch directly while `.7z` and `.rar` archives must be unpacked into `Games/` first.

> [!TIP]
> **Best speed & lowest RAM:** Extracting `.7z`/`.rar` downloads (and `.zip` archives that contain large `.wolf` packages) into a regular game folder gives the fastest startup and lowest memory usage. See [Storage Layout & Loading Speed](../guides/packaging_assets.md#storage-layout--loading-speed) for details.

### Low-Memory & Software Rasterization Fallback
For virtual machines, legacy integrated graphics, or environments without Vulkan/GPU drivers, force pure CPU presentation using `--renderer software`:
```bash
./wolf-desktop --renderer software path/to/MyGame/
```
`--renderer auto` already takes this path when the only Vulkan/GL adapter is a software one such as `llvmpipe`. From a checkout, `just desktop path/to/MyGame --renderer software` forwards the extra flags to `wolf-desktop`. This bypasses GPU driver initialization entirely, maintaining rock-solid 60 FPS presentation while reducing working set memory to 87–112 MiB. Every frame is then drawn by the CPU rasterizer; with the default `wgpu` presenter every frame is drawn on the GPU (a zoomed map and "Extend Map" included), which the `F3` HUD's `GPU:` line reports.

> [!TIP]
> For the complete reference of all command-line switches, environment variables, presentation modes (`--present-mode`), and timing flags, consult the [CLI Packaging & Runtime Reference](../reference/cli_tools.md#wolf-desktop-runtime-flags--environment-variables).

---

## Step 3: Controls, Settings & Fullscreen

EasyWolf maps standard keyboard controls, physical gamepads, and hotkeys automatically:

### Player Controls

| Action | Primary Key | Secondary Key | Gamepad |
| :--- | :--- | :--- | :--- |
| **Move** | <kbd>▲</kbd> <kbd>▼</kbd> <kbd>◄</kbd> <kbd>►</kbd> | <kbd>Num 8</kbd> <kbd>Num 4</kbd> <kbd>Num 2</kbd> <kbd>Num 6</kbd> | D-Pad / Left Stick |
| **Confirm / Action** | <kbd>Z</kbd> | <kbd>Enter</kbd> / <kbd>Space</kbd> | <kbd>A</kbd> Button (South) |
| **Cancel / Menu** | <kbd>X</kbd> | <kbd>Esc</kbd> / <kbd>Backspace</kbd> | <kbd>B</kbd> Button (East) |
| **Sub Key (Dash / Turn)** | <kbd>C</kbd> | <kbd>Shift</kbd> | <kbd>X</kbd> Button (West) |

Physical gamepads are read through `gilrs` on Windows, macOS and Linux (the default `linux-gamepad` feature, which needs `libudev-dev` to build; see [Building from Source](building_from_source.md)). A pad with force feedback rumbles briefly where the Android build vibrates (a swipe press, a choice a drag moved to, a tap that moved the cursor) while **Haptics** is on in the settings. Every pad is mapped to the standard layout, as in the web player: <kbd>L1</kbd> and <kbd>L2</kbd> are Sub too, the left stick moves past 30% of its travel, and the face and shoulder buttons are command 123's pad buttons 1 to 12. <kbd>Start</kbd> opens and closes the settings, where the D-pad, <kbd>A</kbd> and <kbd>B</kbd> steer. With the Nintendo layout (**Gamepad Calibration** below) <kbd>B</kbd> confirms and <kbd>A</kbd> cancels.

### In-Game Calibration Hotkeys

| Hotkey | Category | Function |
| :--- | :--- | :--- |
| <kbd>F2</kbd> (or <kbd>Start</kbd>) | Settings | Open and close the in-game Settings modal |
| <kbd>F4</kbd> | Display | Cycle window scaling factor (1x, 2x, 3x, then 1x) |
| <kbd>F11</kbd> | Display | Toggle exclusive fullscreen presentation |
| <kbd>F12</kbd> | System | Soft reset back to the game's title screen |
| <kbd>F1</kbd> | Telemetry | Toggle the in-game telemetry overlay |
| <kbd>Esc</kbd> | Navigation | Dismiss settings modal or close active dialog |

### In-Game Settings Modal (<kbd>F2</kbd>)
Press <kbd>F2</kbd> (or <kbd>Start</kbd> on gamepad) to open the interactive settings overlay. On a touch screen, swiping three fingers down the window opens it too:
- **Controls:** Rebind the keyboard Confirm, Cancel, and Sub keys under **Keyboard Mapping** (synchronized with in-game `SysVar[52..=54]`; picking a key another row holds swaps the two, and a key a game bound outside the offered list stays shown), choose the gamepad **Confirm Button** under **Button Mapping**, and configure the virtual pad layout.
- **Touch:** Tap assist, tap to walk and to interact, **Tap-to-Walk Dash** (**Off**, **Double-Tap** or **Auto Far**: whether a tap walk holds <kbd>Sub</kbd>), the long press time and the two-finger cancel. They apply to the mouse as well as to a touch screen.
- **Display Options:** Toggle integer pixel scaling, aspect ratio stretching, texture filtering (`nearest` vs `linear`, synchronized with `SysVar[140]`), and theme mode.
- **Audio Sliders:** Independent volume controls for Master, BGM, and Sound Effects (0–100%, with BGM/SE synchronized bidirectionally with in-game `SysVar[100..=102]`), and SoundFont bank selection.
- **Gamepad Calibration:** The Controls tab's **Confirm Button** row switches between Xbox layout (<kbd>A</kbd> confirms, <kbd>B</kbd> cancels) and Nintendo layout (<kbd>B</kbd> confirms, <kbd>A</kbd> cancels); a pad or the keyboard can select and flip it like any other row.

---

## Step 4: Configuration & Save Directories

EasyWolf follows standard operating system conventions to keep your games and saves organized:

### Game Saves (`Save/SaveData*.sav`)

1. **Extracted Game Directories (Default / Portable):**
   When launching from an uncompressed game folder, save files are written directly into the game's `Save/` folder (`MyGame/Save/SaveData*.sav` and `MyGame/Save/System.sav`). This matches original `Game.exe` behavior byte-for-byte, keeping your game folder fully self-contained and portable.

2. **Compressed Archives (`.zip`, `.7z`, `.rar`):**
   - **Beside Archive (Primary):** Saves are written to a companion `<ArchiveName>.saves/` folder directly beside the archive (e.g. `MyGame.zip` → `MyGame.saves/Save/SaveData01.sav`).
   - **User Data Fallback:** If the archive sits in a read-only directory, saves fall back safely to your user profile:
     - **Linux & Steam Deck:** `$XDG_DATA_HOME/easywolf/saves/<slug>/`
     - **Windows:** `%LOCALAPPDATA%\easywolf\saves\<slug>\`
     - **macOS:** `~/Library/Application Support/easywolf/saves/<slug>/`

### Global Engine Preferences (`settings.ini`)

Preferences set in the <kbd>F2</kbd> Settings modal are automatically stored in:
- **Linux:** `$XDG_CONFIG_HOME/easywolf/settings.ini` (or `~/.config/easywolf/settings.ini`)
- **Windows:** `%APPDATA%\EasyWolf\settings.ini`
- **macOS:** `~/Library/Application Support/EasyWolf/settings.ini`

---

## Diagnostics & Telemetry Overlay

EasyWolf includes a built-in 5-tab diagnostics HUD that monitors real-time simulation health, memory usage, and scene-graph states:

- Press <kbd>F1</kbd>, <kbd>F3</kbd>, or <kbd>F8</kbd> to open the **Engine Telemetry** monitor (live FPS, microsecond tick times, texture memory, audio latency).
- Press <kbd>F7</kbd> to open the **Pictures Inspector** (z-order compositing table).
- Press <kbd>F9</kbd> to open the **Variables & Switches** explorer.
- Press <kbd>Tab</kbd> to step sequentially through all five tabs.

> [!NOTE]
> For complete metric definitions, register maps, and CSV logging options, consult the [Diagnostics HUD & Telemetry Reference](../reference/diagnostics_hud.md).

---

## Architecture & Internals

> [!TIP]
> For an architectural overview of how `wolf-desktop` interfaces with `winit` for window management, `wgpu` for hardware acceleration, and `cpal` for low-latency audio ring buffers, see the [wolf-host Platform Abstraction Deep Dive](../explanation/internals_host.md).
