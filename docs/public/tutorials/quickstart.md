# Quickstart: Play Your First Game

This guide gets you from a WOLF RPG Editor game folder or `.zip` file to playing in a few minutes. Pick the device you want to play on:

```mermaid
flowchart LR
    Start["Have a WOLF RPG game folder or .zip"] --> Choice{"Where do you want to play?"}
    Choice -->|"No install needed"| Web["Web Browser<br/>Open Live Web Player"]
    Choice -->|"PC, Mac, or Steam Deck"| Desktop["Desktop App<br/>Download wolf-desktop"]
    Choice -->|"Phone, tablet, or handheld"| Android["Android App<br/>Install easywolf-android.apk"]
```

## What You Need

EasyWolf runs your own copy of any WOLF RPG Editor game. Your game can be in either form:

- **A `.zip`, `.7z`, or `.rar` archive** downloaded from itch.io, Freem!, Booth, DLsite, or another store.

- **An unpacked game folder** containing a `Data/` folder (or a packed `Data.wolf` game data file). For Steam games, right-click the game in Steam and choose **Manage → Browse local files** to open its folder.

> [!TIP]
> **Need a free test game?** You can download the official [WOLF RPG Editor Sample Game (Japanese)](https://silversecond.com/WolfRPGEditor/Download.shtml) from SilverSecond, or the [English Sample Project](https://github.com/WoditorTrans2000/WoditorTranslationGallery/releases) from the WOLF RPG Editor Translation Gallery.

---

## Option 1: Play in Your Browser (No Install)

1. Open the [**Live Web Player**](../play/index.html) in Chrome, Edge, Firefox, or Safari.
2. Drag your game's `.zip` archive or folder onto the page.
3. Click or tap the game window once if sound is muted (browsers wait for a click before starting audio).

Your files stay on your device and are never uploaded. Saves are stored locally inside your browser; see the [Browser & Web Player Quickstart](quickstart_browser.md) for offline installation and touch controls.

---

## Option 2: Play on Desktop (Windows, macOS, Linux, Steam Deck)

Download the build for your system from [GitHub Releases](https://github.com/Mysterken/EasyWolf/releases/latest):

| System | Download | How to Start a Game |
| :--- | :--- | :--- |
| **Windows (64-bit)** | [`easywolf-windows-x86_64.zip`](https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-windows-x86_64.zip) | Unzip, then drag your game folder or `.zip` onto `wolf-desktop.exe` (or open `wolf-desktop.exe` to use the library). If Windows SmartScreen appears, choose **More info → Run anyway**. |
| **Linux / Steam Deck** | [`easywolf-linux-x86_64.AppImage`](https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-linux-x86_64.AppImage) | Right-click the file → **Properties** → enable **Executable** (or run `chmod +x easywolf-linux-x86_64.AppImage`), then launch it or add it as a Non-Steam Game. |
| **macOS (Apple Silicon & Intel)** | [`easywolf-macos.dmg`](https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-macos.dmg) | Open the disk image, copy `wolf-desktop` to a folder, then right-click → **Open** on first launch (macOS Gatekeeper blocks unsigned apps on double-click). |

See the [Native Desktop Player Quickstart](quickstart_desktop.md) for save locations, software rendering mode, and controller options.

---

## Option 3: Play on Android or a Handheld

1. Download [`easywolf-android.apk`](https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-android.apk) on your phone, tablet, or Android handheld (such as a Retroid Pocket, AYN Odin, or Anbernic device).
2. Open the APK file, allow **Install unknown apps** if Android asks, and tap **Install**.
3. Open EasyWolf, tap **Add Game**, and pick your game folder or archive (or place games in `EasyWolf/Games/`).
4. Tap the game card to start playing. Press the Android **Back** button or swipe three fingers down to open Settings, edit your on-screen touch layout, or remap a USB/Bluetooth controller.

See the [Android Player & Handhelds Quickstart](quickstart_android.md) for all touch gestures, customizable controls, and save transfers.

---

## Basic Controls

| Action | Keyboard | Gamepad |
| :--- | :--- | :--- |
| **Move** | Arrow keys or Numpad `8`, `4`, `2`, `6` | D-Pad or Left Stick |
| **Confirm / Interact** | `Z`, `Enter`, or `Space` | `A` button (bottom) |
| **Cancel / Menu** | `X`, `Esc`, or `Backspace` | `B` button (right) |
| **Sub / Dash** | `C` or `Shift` | `X` button (left) |
| **Open Settings** | `F2` | `Start` (or Android Back / 3-finger swipe down) |
| **Fast-Forward** | `F5` or `` ` `` | Remappable in Settings |
| **Fullscreen (Desktop / Web)** | `F11` | — |
| **Return to Title** | `F12` | `Select` + `Start` (Android) / `F12` (Desktop & Web) |

> [!NOTE]
> Desktop and Android saves (`SaveData01.sav`, `System.sav`, etc.) use the exact same format as Windows `Game.exe`, so you can copy save files freely between Windows, macOS, Linux, and Android.

---

## Next Steps

- **Package your own game** for Windows, macOS, Linux, Android, and the Web without installing dev tools: [Package Your Game](package_your_game.md).

- **Install a translation patch or custom font:** [Game Patches, Mod Overlays & SoundFonts](../guides/game_patches.md).

- **Compile EasyWolf from source:** [Building EasyWolf from Source](building_from_source.md).
