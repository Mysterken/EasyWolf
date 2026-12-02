# Android Player & Handhelds Quickstart

EasyWolf provides a high-performance native Android runtime (`crates/wolf-android`) engineered for Android smartphones, tablets, and dedicated handheld gaming consoles (such as Retroid Pocket, Ayn Odin, or Anbernic devices). Built directly on the Android NDK and `NativeActivity`, it delivers low-latency AAudio synthesis, hardware-accelerated Vulkan/OpenGL ES rendering, and seamless support for touch controls and physical gamepads.

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#step-1-install-the-android-player">Step 1: Install the Android Player</a></li>
    <li><a href="#step-2-add-games-to-your-library">Step 2: Add Games to Your Library</a></li>
    <li><a href="#step-3--touch-gestures--handheld-controls">Step 3: Touch Gestures & Handheld Controls</a></li>
    <li><a href="#step-4--settings-drawer--save-data-sync">Step 4: Settings Drawer & Save Data Sync</a></li>
    <li><a href="#troubleshooting-android-playback">Troubleshooting Android Playback</a></li>
    <li><a href="#architecture--internals">Architecture & Internals</a></li>
  </ul>
</details>

---

## Step 1: Install the Android Player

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

*(For release notes, checksums, and older versions, visit **[GitHub Releases](https://github.com/Mysterken/EasyWolf/releases/latest)**).*

### Sideloading Steps

1. **Download:** Open the link above on your Android device to download `easywolf-android.apk`.
2. **Enable Unknown Apps:** If prompted by Android, tap **Settings** and enable **"Allow from this source"** for your browser or file manager.
3. **Install:** Tap **Install** in the package installer.
4. **Grant Storage Permission:** On first launch, grant storage access so the launcher can discover games stored in your device's `Download/` or `EasyWolf/` folders.

> [!TIP]
> **Developer Setup & Source Compilation:**
> If you are compiling the Android player from source with custom NDK flags or developing engine features, see our [Building EasyWolf from Source](building_from_source.md) tutorial.

---

## Step 2: Add Games to Your Library

The standard `easywolf-android.apk` acts as a multi-game library launcher:

- **Direct `.zip` Archives (`EasyWolf/Games/`):** When using the shared storage folder (`EasyWolf/Games/`), you can drop `.zip` game archives directly into it. Playable `.zip` entries show a **`ZIP`** badge on their launcher card; the launcher reads only the ZIP central directory and serves loose entries on demand without unzipping (`.wolf` packages inside a `.zip` are loaded into RAM at launch). You can also unpack a `.zip` in place at any time via **⋮ / long-press → Extract Game**, which preserves your saves, patches, favorites, and custom metadata and lets you delete or keep the backup `.zip` without creating duplicate cards.
- **Unpacked Game Folders (Fastest):** Place game folders (containing `Data/` or `Data.wolf`) inside `EasyWolf/Games/` for the fastest startup and lowest memory usage.
- **In-App File Picker (`.zip`, `.7z`, `.rar`, or Folder):** Tap **"Add Game"** in the launcher interface to import a game folder or `.zip` / `.7z` / `.rar` archive using Android's Storage Access Framework (SAF). Note that `.7z` and `.rar` archives do not run unextracted on Android: importing one—or tapping **"Install Game"** on a `.7z`/`.rar` placed in `EasyWolf/Games/`—unpacks it into a game folder first.
- **New Indicators, Notifications & Duplicate Protection:** Newly imported games display a green round badge next to their icon until launched, and launching that game clears its status-bar notification and app-icon badge (foreground job completions and transient notices clear automatically when viewing the launcher). If an import matches an already-installed game or title, EasyWolf prompts you to **Update / Replace** (keeping saves and patches), **Install Separately**, or **Cancel** before unpacking. You can keep browsing, searching, and inspecting details while an import or removal runs in the background.

> [!TIP]
> For best performance and lowest RAM on mobile—especially for games packed with large `.wolf` files—keep games as unpacked folders rather than inside a `.zip`. See [Storage Layout & Loading Speed](../guides/packaging_assets.md#storage-layout--loading-speed).

> [!NOTE]
> Looking to package an individual game into its own installable APK, with the game's title and icon? You don't need the Android SDK or a phone: follow [Package Your Game](package_your_game.md), which builds the APK with the EasyWolf desktop app.

---

## Step 3: Touch Gestures & Handheld Controls

EasyWolf delivers a tailored control scheme for touchscreens, multi-finger gestures, and dedicated gaming handhelds:

### Multi-Finger Touch Gestures

The entire game canvas acts as an interactive touch surface with intuitive gestures:

| Gesture | Action | In-Game Behavior |
| :--- | :--- | :--- |
| **Single Finger Tap** | Confirm / Select / Click | Advances text dialogs and answers the choice row under your finger (anywhere across the choice window when the game's windows ignore the mouse). On a menu the game draws itself, tapping an item moves the cursor to it and tapping it again confirms; beside a small arrow cursor, the row's label counts as the item. In games that read the mouse directly, a quick tap clicks on lift, resting a finger briefly holds the left mouse button, and holding still for the long-press time right-clicks. On the map it walks to the tapped tile or activates the event there. |
| **Single Finger Drag** | Move the Highlight / Hover | The highlight of a choice window or a game-drawn menu follows your finger without confirming. In games that read the mouse directly, dragging immediately moves the cursor to hover without clicking, while holding briefly before dragging drags with the left button held. A list too long to explore in advance is followed over the rows that were reached. On a screen whose items cannot be located, the drag steps the cursor in the drag's direction instead. On the map, a drag steers the hero only with the on-screen gamepad off (next row). |
| **Single Finger Drag on the Map** (gamepad off) | Walk | With **Settings → Controls → Virtual Pad Layout** set to **Off**, put one finger on the game and drag: an invisible joystick centres where it landed and walks the hero in eight directions until you lift, without triggering a tap-walk. A second finger, a message or a menu ends it until you lift and drag again. It is not available while a message or choice window is open, or in games that read the mouse themselves. |
| **Double Tap on the Map** | Dash | A second tap on the same tile (or one beside it) within half a second holds <kbd>Sub</kbd> (<kbd>C</kbd> / <kbd>Shift</kbd>) while the hero walks there. The hero runs only in games that have their own dash on that key. **Settings → Touch → Tap-to-Walk Dash** chooses **Off**, **Double-Tap** (the default) or **Auto Far** (a single tap 4 or more tiles away dashes). |
| **Tap in a Black Bar** | Advance Text | Advances a message without a finger over the text. It never picks a choice or walks the hero, and does nothing for games whose windows read the mouse themselves. |
| **Two-Finger Vertical Drag** | Mouse Wheel | Drag up for wheel up, down for wheel down, for games that read the wheel. Drag over the game or the side bars. |
| **Two-Finger Tap** | Cancel / Menu (<kbd>X</kbd>) / Right-Click | Instantly cancels the current dialog or opens the main party menu anywhere on the screen (and sends a right-click in games or native windows that read the mouse). |
| **Two-Finger Long Rest (2s)** | Return to Library | Keeping two fingers still on the game canvas for 2 seconds exits the active game and returns to your library. Fingers that drag, as to turn the wheel, never exit; lift them all to rest again. |
| **Three-Finger Tap** | Diagnostics HUD (<kbd>F1</kbd>) | Tapping three fingers simultaneously cycles through the developer Diagnostics HUD. |
| **Three-Finger Swipe Down** | Settings | Opens the Settings Drawer. All three fingers must be on the game or the bars beside it, not on a button of the on-screen gamepad or on the Dynamic Joystick. |

**Settings → Touch** tunes these gestures, per game or for every game:

- **Menu Tap Probing** (on by default): on a menu the game draws itself, a tap finds the item under your finger and a drag moves the highlight with it. Off, a tap there is a plain Confirm and a drag steps the cursor in the drag's direction.
- **Margin Tap to Advance** (on by default): a tap in a black bar advances a message. Off, taps in the bars do nothing.
- **Swipe Sensitivity** (4 mm to 16 mm, default 8 mm): how far a finger drags for one cursor step, measured on the screen, so it feels the same on every phone and at every game resolution. A shorter distance moves the cursor faster.

---

### On-Screen Virtual Controls

When playing without a physical controller, EasyWolf displays a responsive on-screen overlay:

| Control | Position | Mapped Action |
| :--- | :--- | :--- |
| **D-Pad / Joystick** | Bottom-left | 8-way directional character movement |
| **<kbd>Z</kbd> Button** | Bottom-right | Confirm, Interact, Advance Dialog |
| **<kbd>X</kbd> Button** | Bottom-right | Cancel, Open In-Game Menu |
| **<kbd>C</kbd> Button** | Bottom-right | Sub Key, Turn in Place |
| **<kbd>Shift</kbd> (Dash)** | Bottom-right | Hold to run / sprint |

- **Classic D-Pad vs. Dynamic Floating Joystick:** In Settings (<kbd>F2</kbd> or side drawer), you can choose between a static fixed D-Pad or a dynamic floating joystick that anchors wherever your left thumb touches.
- **Live Touch Layout Editor (`Settings → Controls → Customize Touch Layout`):** While a game is running, open **Settings → Controls → Customize Touch Layout** to pause the game and freely drag, resize, add, or delete any virtual control (including the D-Pad and custom buttons) directly over the live game frame. Each button supports **Hold** or **Toggle** (latched) behavior, custom labels, **Circle** or **Pill** shapes, per-button size/opacity, and targets prioritizing keys auto-detected from the game. Separate **Portrait** and **Landscape** layouts are saved per game (`<game>.controls.toml`), and you can apply built-in presets (**Auto**, **Classic RPG**, **Action / Horror**, **Touch-First**) or save your own reusable named presets. *(Hidden automatically when a commercial pack locks `pad_layout = "off"` or `mode = "mouse_direct"`.)*
- **Quick Actions Edge Pill (`Settings → Touch → Quick Actions`):** When **Virtual Pad Layout** is **Off** (touch-only play), a small handle on the edge of the screen expands a compact strip with **SET** (Settings), **FF** (latched Fast-Forward), **CTRL** (hold to skip text in games that check <kbd>Ctrl</kbd>), **SUB** (hold <kbd>Sub</kbd> / <kbd>Shift</kbd>), and up to four extra keyboard or gamepad buttons the game was detected to read. It hides automatically while an on-screen gamepad, Settings drawer, or text input box is open.
- **Haptic Feedback:** Touching virtual controls delivers subtle, low-latency vibration (adjustable in Settings).
- **Auto-Hide:** When a physical gamepad or external keyboard is connected, on-screen controls hide automatically.

---

### Dedicated Android Handhelds & Physical Controllers

EasyWolf natively detects physical controller inputs via the Android NDK with zero button mapping required:

- **Supported Devices:** Retroid Pocket, Ayn Odin, Anbernic, and standard Bluetooth/USB controllers (Xbox, PlayStation, Switch Pro, 8BitDo).

| Controller Button | WOLF RPG Action | Keyboard Equivalent |
| :--- | :--- | :--- |
| **D-Pad / Left Analog Stick** | Character Movement | <kbd>▲</kbd> <kbd>▼</kbd> <kbd>◄</kbd> <kbd>►</kbd> |
| **<kbd>A</kbd> Button (South)** | Confirm / Action | <kbd>Z</kbd> / <kbd>Enter</kbd> |
| **<kbd>B</kbd> Button (East)** | Cancel / Menu | <kbd>X</kbd> / <kbd>Esc</kbd> |
| **<kbd>X</kbd> Button (West)** | Sub Key / Dash | <kbd>C</kbd> / <kbd>Shift</kbd> |
| **<kbd>Start</kbd>** | In-Game Settings Modal | <kbd>F2</kbd> |
| **<kbd>Select</kbd> + <kbd>Start</kbd>** | Soft Reset to Title | <kbd>F12</kbd> |
| **<kbd>L1</kbd> / <kbd>R1</kbd>** | Page Navigation in Menus | <kbd>PageUp</kbd> / <kbd>PageDown</kbd> |

- **Per-Game Gamepad Remapping (`Settings → Controls → Gamepad Remapping`):** While a game is open, you can rebind any controller button to game-detected keys, core WOLF actions, any keyboard key (`A–Z`, `0–9`, `F1–F12`, `Space`, `Tab`, `LCtrl`, etc.), `P1`–`P15`, **Fast-Forward**, or **Settings**. Use **`+ Add Key`** to open the categorized key picker (with a **"Type or press key…"** filter and physical keyboard capture), then press any controller button to bind it with optional **Hold / Toggle** latching. Bindings save per game beside the touch layout in `<game>.controls.toml`.

---

## Step 4: Settings Drawer & Save Data Sync

### Opening the Settings Drawer
- **Back Button or Three-Finger Swipe Down:** Pressing your device's **Back button** (or making Android's Back gesture), or swiping three fingers down the game, slides open the **Settings Drawer**. The game loop automatically pauses while the drawer is open.
- **Adjusting Settings:** Touch-friendly sliders allow adjusting Master, BGM, and SE volume levels, D-Pad scale/opacity, and display filters.

### Save Data & Cross-Platform Interoperability
EasyWolf maintains **100% binary save interoperability** with official WOLF RPG Editor releases on Windows:
- **Save Location:** Save files (`Save01.sav`, `Save02.sav`, etc.) are written to internal app storage:
  ```text
  /sdcard/Android/data/com.easywolf.player/files/saves/<game_id>/
  ```
- **Cross-Platform Transfer:** You can copy save files between Android, the Web player, and your PC. Copying `Save01.sav` directly into your PC game's `Save/` folder lets you resume your playthrough seamlessly.

---

## Troubleshooting Android Playback

<div class="feature-grid">
  <div class="feature-card">
    <div class="feature-card-title">📁 Storage Permissions on Android 11+</div>
    <div class="feature-card-desc">
      If the launcher cannot detect your game folders, open device <strong>Settings → Apps → EasyWolf → Permissions</strong> and ensure <strong>"All files access"</strong> is enabled.
    </div>
  </div>
  <div class="feature-card">
    <div class="feature-card-title">🔤 Font Rendering Issues (Tofu)</div>
    <div class="feature-card-desc">
      EasyWolf includes built-in Japanese font fallbacks (Shinonome and Noto Sans JP). If text appears misaligned, open Settings (<kbd>F2</kbd>) and verify font fallback is set to <strong>Auto</strong>.
    </div>
  </div>
  <div class="feature-card">
    <div class="feature-card-title">🔇 Audio Silence or Stuttering</div>
    <div class="feature-card-desc">
      Ensure your device is not in Silent mode. In Settings (<kbd>F2</kbd>), verify that <strong>AAudio</strong> is selected as the active audio backend.
    </div>
  </div>
</div>

---

## Architecture & Internals

> [!TIP]
> For detailed coverage of Android lifecycle handling (`APP_CMD_INIT_WINDOW`, `APP_CMD_TERM_WINDOW`), AAudio low-latency callback scheduling, and NDK input pumping, see the [wolf-host Platform Abstraction Deep Dive](../explanation/internals_host.md).
