# Native Desktop Player Quickstart

Run WOLF RPG Editor games natively on Windows, macOS, Linux, and Steam Deck with hardware GPU rendering, gamepad support, and the same `.sav` save files as Windows `Game.exe`.

**First release:** whole playthroughs are mostly untested, so keep copies of your saves. The macOS version is untested, and games with Pro protection are not supported.

## Step 1: Download EasyWolf

Download the package for your computer from [GitHub Releases](https://github.com/Mysterken/EasyWolf/releases/latest):

| Platform | Download | Notes |
| :--- | :--- | :--- |
| **Windows (64-bit)** | [`easywolf-windows-x86_64.exe`](https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-windows-x86_64.exe) | Runs as it is (no installer needed). A `.zip` with the licences (the program inside is named `wolf-desktop.exe`) and 32-bit/ARM64 builds are also on Releases. |
| **Linux / Steam Deck** | [`easywolf-linux-x86_64.AppImage`](https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-linux-x86_64.AppImage) | Works on SteamOS and desktop Linux. A standalone `wolf-desktop` `.tar.gz` archive is also on Releases. |
| **macOS (Universal)** | [`easywolf-macos.dmg`](https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-macos.dmg) | Contains the universal `wolf-desktop` binary for both Apple Silicon (M1–M4) and Intel Macs. |

Want to compile from source instead? Follow [Building EasyWolf from Source](building_from_source.md).

## Step 2: Launch Your Game

Open EasyWolf with no game selected to launch the **Console Shelf** library, which lists the games in your `Games/` folder. You can also launch a game directly:

- **Windows:** Drag your game folder or `.zip` archive onto the downloaded `easywolf-windows-x86_64.exe`, or run `.\easywolf-windows-x86_64.exe "C:\Path\To\MyGame\"` in PowerShell. If Windows SmartScreen warns about an unrecognized app, click **More info → Run anyway**.

- **Linux and Steam Deck:** First mark the AppImage as executable (right-click it → **Properties** → enable **Executable**, or run `chmod +x easywolf-linux-x86_64.AppImage`), then launch it or pass a game path: `./easywolf-linux-x86_64.AppImage path/to/MyGame/`. On Steam Deck, switch to Desktop Mode, mark the AppImage executable, right-click it, and choose **Add to Steam** to launch from Gaming Mode with controller support.

- **macOS:** Open the `.dmg` disk image, copy `wolf-desktop` into a folder (such as `Applications`), then right-click `wolf-desktop` → **Open** on first launch to allow the unsigned binary past macOS Gatekeeper (or allow it in **System Settings → Privacy & Security**). From Terminal, run `./wolf-desktop /path/to/MyGame/`.

### Playing Directly from Archives

When launched from the command line or drag-and-drop, EasyWolf opens unencrypted single-file `.zip`, `.7z`, and `.rar` archives without extracting them first (replace `wolf-desktop` with your downloaded filename):

```bash
./wolf-desktop path/to/MyGame.zip
./wolf-desktop path/to/MyGame.7z
./wolf-desktop path/to/MyGame.rar
```

- **`.zip` archives** read only their file list at startup and unpack loose files on demand (packed `.wolf` game archives inside a `.zip` are loaded into RAM at launch).

- **`.7z` and `.rar` archives** must be decoded into RAM as a whole on launch. In the Console Shelf library (the `Games/` folder described in Step 4), `.zip` games launch directly. The library does not unpack `.7z` and `.rar` archives for you: unpack them into the `Games/` folder yourself, or drop them onto `wolf-desktop` outside the library.

> [!TIP]
> For fastest startup and lowest memory use, extract `.7z`, `.rar`, or large `.wolf`-packed `.zip` downloads into a normal folder. See [Storage Layout & Loading Speed](../guides/packaging_assets.md#storage-layout--loading-speed).

### Software Rendering Fallback (Older GPUs or VMs)

If you are running inside a virtual machine or on older graphics hardware without GPU drivers, start EasyWolf in CPU software rendering mode:

```bash
./wolf-desktop --renderer software path/to/MyGame/
```

The default `--renderer auto` mode also switches to CPU rendering automatically when no hardware GPU driver is available. Software mode runs at 60 FPS using roughly 87–112 MiB of RAM. For all CLI flags, see the [CLI Packaging & Runtime Reference](../reference/cli_tools.md#wolf-desktop-runtime-flags--environment-variables).

### Using the Game Library Launcher

Launching `wolf-desktop` without a game path opens the **Console Shelf** launcher:

- **Find a game:** Search by title (`Ctrl+F`, `Cmd+F` on macOS), or change the sort order (for example by title or most recently played).
- **Add a game:** Press **Add Game** and pick the game's folder, or a `.zip`, `.7z`, `.rar` or `Data.wolf` file, in your system's file picker. You can also drop it onto the window, or copy it into the `Games/` folder.
- **Game menu:** Right-click a card or a list row (or hold the left button, or use the menu icon of a list row) for **Play**, **Favorite**, **Edit Details...**, **Game Settings...**, **Export / Package...** (builds versions of that game for other platforms) and **Remove...**. A click outside the menu, or `Escape`, closes it.
- **Favorites:** Mark a game from its menu. The **FAVORITES** chip above the games shows only those.
- **Edit details:** Change the title, the version label and the icon that the library shows; the game itself is not changed.
- **Game settings:** Settings for one game, kept apart from the others and used when you play it from the library.

Keyboard shortcuts of the library:

| Key | Action |
| :--- | :--- |
| Arrow keys, `Tab` | Pick a game |
| `Enter` | Play the picked game |
| `Ctrl+F` (`Cmd+F` on macOS) | Search |
| `F2` | Edit the details of the picked game (with none picked, open Settings) |
| `Delete` | Remove the picked game, after asking |
| `Escape` | Close the menu or sheet |

### New Versions

When the library opens, EasyWolf asks GitHub for its latest release, at most once a day. When there is a newer one, a line below the games says **EasyWolf X is available**, with **View** (opens the release page in your browser) and **Dismiss** (that version is not named again; a later one is). With the keyboard, press `Down` from the last row of games to reach the line, then `Enter`. Pre-releases are not announced.

- **What is sent:** a plain request to `api.github.com` with the client name `EasyWolf-App`. No identifier, no game, nothing about you. As with any web request, GitHub sees your IP address.
- **Turn it off:** switch off **Check for Updates Automatically** in **Settings → System**. The **Check for Updates** button there still checks when you press it.
- **Never checked:** when a game is started directly, and in a packaged game.

The **Saves Manager** and **Patch Manager** are in the [Android app](quickstart_android.md) only.

## Step 3: Controls, Settings, and Hotkeys

### Default Controls

| Action | Primary Key | Alternate Key | Gamepad |
| :--- | :--- | :--- | :--- |
| **Move** | Arrow keys | Numpad `8`, `4`, `2`, `6` | D-Pad or Left Stick |
| **Confirm / Interact** | `Z` | `Enter` or `Space` | `A` button (bottom) |
| **Cancel / Menu** | `X` | `Esc` or `Backspace` | `B` button (right) |
| **Sub / Dash** | `C` | `Shift` | `X` button (left), `L1`, or `L2` |

Controllers (Xbox, PlayStation, Switch Pro, and Steam Deck built-in controls) work automatically. Controllers with vibration rumble briefly on menu and touch-assist cues while **Haptics** is enabled.

### In-Game Hotkeys

| Key | Action |
| :--- | :--- |
| `F2` (or `Start` on gamepad) | Open or close the Settings window |
| `F4` | Cycle window scale (`1x`, `2x`, `3x`) |
| `F5` or `` ` `` | Hold or toggle fast-forward |
| `F11` | Toggle fullscreen |
| `F12` | Soft reset back to the title screen |
| `F1`, `F3`, or `F8` | Open the Engine Telemetry HUD (requires **Developer Mode** in **Settings → System**) |
| `F7` / `F9` | Open the Pictures HUD / Variables HUD (`Tab` cycles tabs; requires **Developer Mode**) |
| `Esc` | Close Settings or active overlay |

### Adjusting Settings (`F2`)

Press `F2`, press `Start` on a controller, or swipe three fingers down on a touchscreen to open Settings:

- **Controls:** Switch **Confirm Button** between Xbox (`A` confirms) and Nintendo (`B` confirms) under **Controller**, rebind Confirm/Cancel/Sub under **Keyboard**, or toggle touch pad options.

- **Touch:** Tune tap-to-walk, **Tap-to-Walk Dash** (`Off`, `Double-Tap`, or `Auto Far`), long-press timing, and two-finger cancel (these also work with a mouse).

- **Display:** Choose the **Scale Mode** (`Aspect Fit`, `Integer`, or `Stretch`), the **Texture Filter** (`Nearest`, `Sharp`, `Smooth`, `CRT`, or `LCD`), and the **Theme Mode**.

- **Audio:** Adjust Master, BGM, and SE volume independently, toggle UI sounds, and select a custom `.sf2` SoundFont (MIDI instrument bank) for MIDI music.

## Step 4: Where Saves, Library Games, and Settings Are Stored

### Game Saves

- **Unpacked game folder (default):** Saves write directly to `<YourGame>/Save/` (`SaveData01.sav`, `System.sav`, etc.), matching Windows `Game.exe` so the folder stays portable.

- **Archive launch (`.zip`, `.7z`, `.rar`):** Saves write to a companion `<ArchiveName>.saves/Save/` folder right next to the archive. If that folder is read-only, saves fall back to your user data folder (with a subfolder named after the game):
  - **Windows:** `%LOCALAPPDATA%\easywolf\saves\<game-name>\`
  - **Linux / Steam Deck:** `~/.local/share/easywolf/saves/<game-name>/` (or `$XDG_DATA_HOME/easywolf/saves/<game-name>/`)
  - **macOS:** `~/Library/Application Support/easywolf/saves/<game-name>/`

### Console Shelf Library (`Games/`)

If you create a `Games/` folder right next to the EasyWolf binary, the shelf stores games there (portable mode). Otherwise, it uses the `Games/` folder inside your user data directory (`%LOCALAPPDATA%\easywolf\Games\`, `~/.local/share/easywolf/Games/`, or `~/Library/Application Support/easywolf/Games/`).

### Engine Preferences (`settings.ini`)

- **Windows:** `%APPDATA%\EasyWolf\settings.ini`
- **Linux / Steam Deck:** `~/.config/easywolf/settings.ini` (or `$XDG_CONFIG_HOME/easywolf/settings.ini`)
- **macOS:** `~/Library/Application Support/EasyWolf/settings.ini`

> [!NOTE]
> For detailed telemetry metrics, picture z-order inspection (`F7`), and variable debugging (`F9`), see the [Diagnostics HUD & Telemetry Reference](../reference/diagnostics_hud.md).
