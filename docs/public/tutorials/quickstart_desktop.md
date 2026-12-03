# Native Desktop Player Quickstart

Run WOLF RPG Editor games natively on Windows, macOS, Linux, and Steam Deck with hardware GPU rendering, gamepad support, and full save compatibility with Windows `Game.exe`.

## Step 1: Download EasyWolf

Download the package for your computer from [GitHub Releases](https://github.com/Mysterken/EasyWolf/releases/latest):

| Platform | Download | Notes |
| :--- | :--- | :--- |
| **Windows (64-bit)** | [`easywolf-windows-x86_64.zip`](https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-windows-x86_64.zip) | Unzips to `wolf-desktop.exe` (no installer needed). A standalone `.exe` and 32-bit/ARM64 builds are also on Releases. |
| **Linux / Steam Deck** | [`easywolf-linux-x86_64.AppImage`](https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-linux-x86_64.AppImage) | Works on SteamOS and desktop Linux. A standalone `wolf-desktop` `.tar.gz` archive is also on Releases. |
| **macOS (Universal)** | [`easywolf-macos.dmg`](https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-macos.dmg) | Contains the universal `wolf-desktop` binary for both Apple Silicon (M1–M4) and Intel Macs. |

Want to compile from source instead? Follow [Building EasyWolf from Source](building_from_source.md).

## Step 2: Launch Your Game

Open EasyWolf with no game selected to launch the **Console Shelf** library, where you can add games and manage cover art and per-game settings. You can also launch a game directly:

- **Windows:** Unzip the download and drag your game folder or `.zip` archive onto `wolf-desktop.exe`, or run `.\wolf-desktop.exe "C:\Path\To\MyGame\"` in PowerShell. If Windows SmartScreen warns about an unrecognized app, click **More info → Run anyway**.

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

- **`.7z` and `.rar` archives** must be decoded into RAM as a whole on launch. In the Console Shelf library (`Games/` folder, located beside the EasyWolf binary if you create a `Games` folder there, or in your user data folder listed in Step 4), `.zip` games launch directly while `.7z` and `.rar` archives are unpacked first.

> [!TIP]
> For fastest startup and lowest memory use, extract `.7z`, `.rar`, or large `.wolf`-packed `.zip` downloads into a normal folder. See [Storage Layout & Loading Speed](../guides/packaging_assets.md#storage-layout--loading-speed).

### Software Rendering Fallback (Older GPUs or VMs)

If you are running inside a virtual machine or on older graphics hardware without GPU drivers, start EasyWolf in CPU software rendering mode:

```bash
./wolf-desktop --renderer software path/to/MyGame/
```

The default `--renderer auto` mode also switches to CPU rendering automatically when no hardware GPU driver is available. Software mode runs at 60 FPS using roughly 87–112 MiB of RAM. For all CLI flags, see the [CLI Packaging & Runtime Reference](../reference/cli_tools.md#wolf-desktop-runtime-flags--environment-variables).

### Using the Game Library Launcher

Launching `wolf-desktop` without a game path opens the **Console Shelf** launcher, which shares the same library tools as Android plus desktop packaging integration:

- **Drag and Drop, Search, Filter, and Sort:** Drop a game folder or `.zip` / `.7z` / `.rar` archive directly onto the window to import or launch it, search by title, switch **ALL** / **FAVORITES**, or sort the shelf (Recent, Play Time, A–Z).
- **Add Games & Install States:** Use **Add Game** (**Pick Game Folder** or **Pick Archive**). Archives queued for extraction show **TAP TO INSTALL**; newly added ready games display a green indicator dot until played.
- **Game Card Menu:** Click the menu icon (or right-click a card) for **Play** / **Install Game**, **Extract Game**, **Game Settings**, **Favorite** / **Unfavorite**, **Edit Details**, **Saves Manager** (**Export ZIP**, **Import Saves**, **Undo Last Import**), **Patch Manager** (**+ Add patch**, `#N` priority reorder, **Reset to original**), **Export / Package...** (opens the cross-platform packager pre-filled with that game), and **Remove from Library**.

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

- **Display:** Choose sharp pixel scaling (**Integer Scaling**), screen fit, crisp (`Nearest`) or smooth (`Linear`) image filtering, retro shaders, and light/dark theme.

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
