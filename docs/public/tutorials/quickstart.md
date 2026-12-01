# Quickstart: Play Your First Game

Welcome to EasyWolf! In this tutorial, you will launch and play a WOLF RPG Editor game using EasyWolf in under 5 minutes.

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#play-in-your-browser-zero-installation">Play in Your Browser (Zero Installation)</a></li>
    <li><a href="#native-desktop-player">Native Desktop Player</a></li>
    <li><a href="#android-player--handhelds">Android Player & Handhelds</a></li>
    <li><a href="#next-steps">Next Steps</a></li>
  </ul>
</details>

You can choose between playing directly in your web browser with zero installation, running the high-performance native desktop client, or taking your games on the go with the native Android player.

## Play in Your Browser (Zero Installation)

The quickest way to jump into a game is through the interactive WebAssembly player. It runs entirely inside your browser with hardware-accelerated WebGL2 rendering and embedded SoundFont MIDI synthesis.

<div class="feature-card" style="margin: 20px 0; border-left: 3px solid #ff7043;">
  <div class="feature-card-title">🚀 Launch Online Player</div>
  <div class="feature-card-desc">
    Open the <a href="../play/index.html"><strong>Live Web Player</strong></a> in Chrome, Firefox, Safari, or Edge. You can drag and drop your game files directly into the player window.
  </div>
</div>

### Prepare Your Game Files
EasyWolf accepts WOLF RPG Editor games in two formats:
- **ZIP Archive:** A `.zip` archive containing the game's `Data/` folder and `Game.dat`.
- **Game Directory:** The uncompressed root folder containing `Data/` (or encrypted `Data.wolf`).

> [!TIP]
> **Locating Your Installed Games:**
> - **Steam Games:** Right-click the game in your Steam Library &rarr; **Manage** &rarr; **Browse local files** (typically located in `~/.steam/steam/steamapps/common/<GameName>` on Linux/Steam Deck or `C:\Program Files (x86)\Steam\steamapps\common\<GameName>` on Windows).
> - **itch.io / Freem! / DLsite / Booth:** Extract the downloaded game `.zip` archive into any folder on your computer. Drag either that folder or the `.zip` archive directly into EasyWolf.
> - **Save Interoperability:** Save files (`Save00.sav` through `Save20.sav`) are 100% bit-compatible across official Windows `Game.exe`, native EasyWolf desktop, Android, and the web player. You can freely copy your `.sav` files between platforms!

> [!TIP]
> If you do not have a game handy, you can test with official sample projects and templates:
> - **Official Japanese Release:** Download the official [WOLF RPG Editor & Sample Game](https://silversecond.com/WolfRPGEditor/Download.shtml) (*サンプルゲーム* / *基本システム*) from SmokingWOLF (SilverSecond).
> - **English Community Edition:** Download the [English WOLF RPG Editor Translation](https://github.com/WoditorTrans2000/WoditorTranslationGallery/releases) from the Woditor Translation Gallery, which includes an English-translated sample project ready to play.

### Drag and Drop
Drag your `.zip` archive or game folder onto the player dropzone. The engine mounts an in-memory virtual filesystem, boots the audio engine, and presents the game title screen immediately.

| Action | Primary Key | Secondary Key | Gamepad |
| :--- | :--- | :--- | :--- |
| **Move** | <kbd>▲</kbd> <kbd>▼</kbd> <kbd>◄</kbd> <kbd>►</kbd> | <kbd>Num 8</kbd> <kbd>Num 4</kbd> <kbd>Num 2</kbd> <kbd>Num 6</kbd> | D-Pad / Left Stick |
| **Confirm / Action** | <kbd>Z</kbd> | <kbd>Enter</kbd> / <kbd>Space</kbd> | <kbd>A</kbd> Button |
| **Cancel / Menu** | <kbd>X</kbd> | <kbd>Esc</kbd> / <kbd>Backspace</kbd> | <kbd>B</kbd> Button |
| **Sub Key** | <kbd>C</kbd> | <kbd>Shift</kbd> | <kbd>X</kbd> Button |

## Native Desktop Player

For low-latency execution with exclusive fullscreen support on Windows, Linux, and macOS, run the native desktop player.

### Download Pre-built Release

If you simply want to play games without installing Rust or compiling from source, download the latest standalone binary for your operating system:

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

#### Launch Your Game
Once downloaded, extract the archive and launch:
- **Windows:** Drag and drop your game folder or `.zip` onto `wolf-desktop.exe`, or run `.\wolf-desktop.exe "C:\Path\To\MyGame\"`
- **Linux / Steam Deck:** `./wolf-desktop path/to/MyGame/`
- **macOS:** Open `wolf-desktop.app` or run `./wolf-desktop /path/to/MyGame/`

> [!TIP]
> **Developer Setup & Source Compilation:**
> If you wish to compile EasyWolf from source or contribute to the engine, follow our dedicated [Building EasyWolf from Source](building_from_source.md) tutorial.

### In-Game Player Hotkeys

| Hotkey | Category | Function |
| :--- | :--- | :--- |
| <kbd>F2</kbd> | Settings | Open and close the in-game Settings modal (Audio, Video, SoundFont, Controls) |
| <kbd>F4</kbd> | Display | Cycle window scaling factor (1x, 2x, 3x, then 1x) |
| <kbd>F11</kbd> | Display | Toggle exclusive fullscreen mode |
| <kbd>F12</kbd> | System | Soft reset back to the game's title screen |
| <kbd>F1</kbd> | Telemetry | Toggle in-game telemetry overlay |
| <kbd>Esc</kbd> | Navigation | Dismiss settings modal or active overlay |

> [!NOTE]
> For advanced developer diagnostics, picture z-order inspection (<kbd>F7</kbd>), and variable registers (<kbd>F9</kbd>), consult the [Diagnostics HUD & Telemetry Reference](../reference/diagnostics_hud.md).

## Android Player & Handhelds

For gaming on the go, EasyWolf runs natively on Android smartphones, tablets, and dedicated handheld consoles (such as Odin, Retroid, or Anbernic devices).

### 1. Download & Sideload the APK

Download the standalone universal APK to your Android device:

<div class="download-grid">
  <a href="https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-android.apk" class="download-btn">
    <div class="download-icon">🤖</div>
    <div class="download-info">
      <span class="download-platform">Android APK (Universal ARM64)</span>
      <span class="download-file">easywolf-android.apk</span>
    </div>
    <span class="download-badge">⬇️ Download</span>
  </a>
</div>

1. Open the downloaded `easywolf-android.apk` file on your device.
2. If prompted by Android, grant **Install Unknown Apps** permission for your browser or file manager.
3. Tap **Install** and launch EasyWolf.

### 2. Adding Games to Your Device

- **Direct `.zip` Archives (`EasyWolf/Games/`):** When using the shared storage folder (`EasyWolf/Games/`), you can drop `.zip` game archives directly into it; the launcher reads the ZIP central directory without unzipping. (For fastest launch and lowest RAM—especially if the game uses `.wolf` packages—prefer an unpacked game folder.)
- **In-App File Picker:** Tap **"Add Game"** in the launcher to import a game folder or `.zip` / `.7z` / `.rar` archive using Android's system document picker. (`.7z` and `.rar` archives are unpacked into a library folder on import before playing.)

### 3. Touch Controls, Gestures & Physical Handhelds

- **On-Screen Gamepad & Dynamic Joystick:** Responsive D-Pad or floating thumb joystick, with action buttons (<kbd>Z</kbd>, <kbd>X</kbd>, <kbd>C</kbd>, <kbd>Shift</kbd>) and haptic vibration feedback.
- **Multi-Finger Gestures:**
  - **Two-finger tap:** Cancel / Open Menu (<kbd>X</kbd>) / Right-Click (in mouse-driven games).
  - **Two-finger vertical drag:** Mouse wheel (up is wheel up).
  - **Tap in a black bar:** Advance a message without covering the text.
  - **Double tap on the map:** Walk there holding <kbd>Sub</kbd>, which runs in games with their own dash on that key.
  - **One-finger drag on the map** (on-screen gamepad off): Steer the hero with an invisible joystick.
  - **Two-finger hold (2 seconds):** Safely return to the game library.
  - **Three-finger tap:** Toggle and cycle the Diagnostics HUD (<kbd>F1</kbd>).
  - **Three-finger swipe down:** Open the settings.
- **Settings Side Drawer:** Press the hardware **Back button** (or make Android's Back gesture), or swipe three fingers down, to slide open the Settings Drawer.
- **Physical Handhelds & Gamepads:** Connect a USB-C or Bluetooth gamepad (Xbox, PlayStation, 8BitDo) or use the integrated controls on your Android handheld (Odin, Retroid). All analog sticks and buttons work with zero configuration.

> [!TIP]
> For complete gesture specifications, scoped storage details, save transfer between PC and Android, and physical controller mappings, check out the [Android Player & Handhelds Quickstart](quickstart_android.html).

## Next Steps

Congratulations on launching your first title! Here are the next guides to explore:

<div class="feature-grid">
  <div class="feature-card">
    <span class="feature-card-icon">📦</span>
    <div class="feature-card-title">Packaging & Distribution</div>
    <div class="feature-card-desc">
      Turn a game into standalone Windows, Linux and macOS releases, an Android APK and a Web build with nothing but the desktop app: follow <a href="package_your_game.html">Package Your Game</a>. Options and compression are in the <a href="../guides/packaging_and_compression.html">Game Packaging Guide</a>.
    </div>
  </div>
  <div class="feature-card">
    <span class="feature-card-icon">🌐</span>
    <div class="feature-card-title">Translation & Modding</div>
    <div class="feature-card-desc">
      Apply non-destructive translations, graphic overhauls, or configure custom SoundFonts in the <a href="../guides/game_patches.html">Game Patches &amp; Modding Guide</a>.
    </div>
  </div>
</div>
