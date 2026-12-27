# Browser & Web Player Quickstart

You can play WOLF RPG Editor games directly in Chrome, Edge, Firefox, or Safari without installing anything. Your game files and saves stay on your own device and are never uploaded to a server.

**First release:** whole playthroughs are mostly untested, so keep copies of your saves. The macOS version is untested, and games with Pro protection are not supported.

## Step 1: Open the Web Player

Open the [**Live Web Player**](../play/index.html) in a modern browser.

> [!TIP]
> **Want to publish your own game on itch.io or GitHub Pages?** The EasyWolf desktop app builds a ready-to-upload web folder automatically. See [Package Your Game](package_your_game.md).

## Step 2: Load Your Game

Choose any of these methods once the player page opens:

1. **Drag and drop a game archive (easiest):** Drop a standard `.zip`, `.7z`, or `.rar` file (not split across multiple parts) containing your game onto the page. Unencrypted `.zip` files start quickest because `.7z` and `.rar` archives must be unpacked into browser memory first.

2. **Drag and drop an unpacked folder:** Drop the game's folder directly onto the window. Desktop browsers read files from the folder on demand without uploading them.

3. **Open a hosted web build:** If a game creator published an EasyWolf web build (`index.html` + `game.zip`), opening that URL streams game files on demand and boots in a few seconds.

Click or tap anywhere on the game canvas once if sound does not start automatically (browsers block audio until your first click or tap).

## Step 3: Controls and Settings

### Keyboard, Touch, and Gamepad

| Action | Keyboard | On-Screen Touch | Gamepad |
| :--- | :--- | :--- | :--- |
| **Move** | Arrow keys or Numpad `8`, `4`, `2`, `6` | D-Pad (bottom-left) | D-Pad or Left Stick |
| **Confirm / Interact** | `Z`, `Enter`, or `Space` | `Z` button | `A` button |
| **Cancel / Menu** | `X`, `Esc`, or `Backspace` | `X` button | `B` button |
| **Sub / Dash** | `C` or `Shift` | `C` button | `X` button |

### Browser Hotkeys

| Key | Action |
| :--- | :--- |
| `F2` | Open or close the in-game Settings menu |
| `F5` or `` ` `` | Hold or toggle fast-forward |
| `F11` | Toggle browser fullscreen |
| `F12` | Soft reset to the title screen |
| `F1` / `F3` / `F4` (or `F9`) | Open developer HUD tabs: Engine (`F1`), Pictures (`F3`), or Variables (`F4` / `F9`). Requires enabling **Developer Mode** in **Settings → System** first. |

For details on the developer HUD panels, see the [Diagnostics HUD & Telemetry Reference](../reference/diagnostics_hud.md).

### Touch Controls on Mobile Browsers

On phones and tablets, touch controls appear automatically and hide if you connect a keyboard or controller.

- **Open Settings:** Swipe three fingers down on the screen (or the black bars around the game).

- **Mouse wheel:** Drag two fingers vertically for games that read the scroll wheel.

- **Touch tuning (`Settings → Touch`):** Configure **Tap-to-Walk Dash** (`Off`, `Double-Tap`, or `Auto Far`), **Menu Tap Probing** (tap items directly in custom menus), **Margin Tap to Advance** (tap black bars to advance dialog), and **Swipe Sensitivity** (`4 mm` to `16 mm`, default `8 mm`).

- **Quick Actions strip** (on by default): An edge handle with **SET** (Settings), **FF** (Fast-Forward), **CTRL** (text skip), **SUB**, and up to four extra keys the game uses. It shows with or without the on-screen gamepad; to hide it, turn off **Settings → Touch → Quick Actions**.

## Step 4: Saves and Offline Play

- **Automatic browser saves:** In-game saves (`Save*.sav`) are stored locally in your browser's site storage (`localStorage`) and stay available when you reopen the tab.

- **Pre-loading existing saves:** If you want to resume a save from your PC or Android device in the browser, place your `.sav` files inside the game's `Save/` folder before dragging the folder or `.zip` onto the Web Player.

- **Play offline (installable web app):** Use your browser's **Install** button in the address bar to add the Web Player to your desktop or home screen for offline use. The browser caches the player and its built-in MIDI music instrument bank locally.

> [!NOTE]
> Private or Incognito browser windows erase local saves as soon as you close them. Always use a normal browser window if you want to keep your progress.

## Common Web Issues

| Problem | Fix |
| :--- | :--- |
| **No sound on startup** | Click or tap once on the game canvas to unlock browser audio. |
| **Hosted web game fails to load (404 / 206 error)** | Download the game's `.zip` and drag it directly onto the Web Player. If you host a web build yourself, make sure your web host allows partial file downloads (HTTP `Range` requests; see [Web PWA & Android Packaging](../guides/packaging_mobile_web.md)). |
| **Sluggish touch or blurry canvas** | Reset browser zoom to `100%` and set **Scale Mode** to **Integer** in Settings (`F2` → **Display**). |
| **Saves disappeared** | Check that you are not playing in Private/Incognito mode and that browser site data was not cleared. |

For how byte-range streaming and WebAssembly audio work under the hood, see [wolf-web Architecture](../explanation/internals_web.md).
