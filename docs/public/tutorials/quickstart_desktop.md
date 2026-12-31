# Native Desktop Player Quickstart

Run WOLF RPG Editor games natively on Windows, macOS, Linux, and Steam Deck with hardware GPU rendering, gamepad support, and the same `.sav` save files as Windows `Game.exe`.

**Before you start:** WOLF RPG Editor 3 (3.00 to 3.73) and 2 (2.00 to 2.29) games are supported, 1.x games are not tested, games with Pro protection are not supported, and the macOS version is untested. Few games have been played to the end so far, so keep copies of your saves.

## Step 1: Download EasyWolf

Download the package for your computer from [GitHub Releases](https://github.com/Mysterken/EasyWolf/releases/latest):

| Platform | Download | Notes |
| :--- | :--- | :--- |
| **Windows (64-bit)** | [`easywolf-windows-x86_64.exe`](https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-windows-x86_64.exe) | Runs as it is (no installer needed). A `.zip` with the licences (the program inside is named `wolf-desktop.exe`) and 32-bit/ARM64 builds are also on Releases. |
| **Linux / Steam Deck** | [`easywolf-linux-x86_64.AppImage`](https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-linux-x86_64.AppImage) | Works on SteamOS and desktop Linux with glibc 2.35 or newer (Ubuntu 22.04), and brings the X11 keyboard library. A standalone `wolf-desktop` `.tar.gz` archive is also on Releases; it needs that library installed (see below). |
| **macOS (Universal)** | [`easywolf-macos.dmg`](https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-macos.dmg) | Contains the universal `wolf-desktop` binary for both Apple Silicon (M1–M4) and Intel Macs. |

Each release after 0.1.0 carries a signed record of the build that made its files. With the [GitHub CLI](https://cli.github.com/), you can check a download before you run it:

```bash
gh attestation verify easywolf-windows-x86_64.exe --repo Mysterken/EasyWolf
```

Want to compile from source instead? Follow [Building EasyWolf from Source](building_from_source.md).

## Step 2: Launch Your Game

Open EasyWolf with no game selected to launch the **Console Shelf** library, which lists your games. You can also launch a game directly:

- **Windows:** Drag your game folder or `.zip` archive onto the downloaded `easywolf-windows-x86_64.exe`, or run `.\easywolf-windows-x86_64.exe "C:\Path\To\MyGame\"` in PowerShell. If Windows SmartScreen warns about an unrecognized app, click **More info → Run anyway**.

- **Linux and Steam Deck:** First mark the AppImage as executable (right-click it → **Properties** → enable **Executable**, or run `chmod +x easywolf-linux-x86_64.AppImage`), then launch it or pass a game path: `./easywolf-linux-x86_64.AppImage path/to/MyGame/`. On Steam Deck, switch to Desktop Mode, mark the AppImage executable, right-click it, and choose **Add to Steam** to launch from Gaming Mode with controller support.

  The `.tar.gz` and bare Linux programs, and games packaged for Linux, load `libxkbcommon-x11` from the system under X11. If it is missing they say so and stop. Install `libxkbcommon-x11-0` (Debian, Ubuntu) or `libxkbcommon-x11` (Fedora, Arch).

- **macOS:** Open the `.dmg` disk image, copy `wolf-desktop` into a folder (such as `Applications`), then right-click `wolf-desktop` → **Open** on first launch to allow the unsigned binary past macOS Gatekeeper (or allow it in **System Settings → Privacy & Security**). From Terminal, run `./wolf-desktop /path/to/MyGame/`.

### Playing Directly from Archives

When launched from the command line or drag-and-drop, EasyWolf opens unencrypted single-file `.zip`, `.7z`, and `.rar` archives without extracting them first (replace `wolf-desktop` with your downloaded filename):

```bash
./wolf-desktop path/to/MyGame.zip
./wolf-desktop path/to/MyGame.7z
./wolf-desktop path/to/MyGame.rar
```

Japanese file names inside an archive are read correctly, with no change to your computer's language.

- **`.zip` archives** read only their file list at startup and unpack loose files on demand (packed `.wolf` game archives inside a `.zip` are loaded into RAM at launch).

- **`.7z` and `.rar` archives** must be decoded into RAM as a whole on launch. The library plays `.zip` games directly. It does not unpack `.7z` and `.rar` archives: unpack them yourself and add the folder, or drop them onto `wolf-desktop` outside the library.

> [!TIP]
> For fastest startup and lowest memory use, extract `.7z`, `.rar`, or large `.wolf`-packed `.zip` downloads into a normal folder. See [Storage Layout & Loading Speed](../guides/packaging_assets.md#storage-layout--loading-speed).

### Software Rendering Fallback (Older GPUs or VMs)

If you are running inside a virtual machine or on older graphics hardware without GPU drivers, start EasyWolf in CPU software rendering mode:

```bash
./wolf-desktop --renderer software path/to/MyGame/
```

The default `--renderer auto` mode also switches to CPU rendering automatically when no hardware GPU driver is available. Software mode runs at 60 FPS using roughly 87–112 MiB of RAM. For all CLI flags, see the [CLI Packaging & Runtime Reference](../reference/cli_tools.md#wolf-desktop-runtime-flags--environment-variables).

### Using the Game Library Launcher

Launching `wolf-desktop` without a game path opens the **Console Shelf** launcher.

![The game library on a computer: a sidebar, game covers, and a bar for the selected game](../images/library.png)

Click a game to select it, and double-click it (or press `Enter`) to play. The bar at the bottom shows the selected game's last play, its saves and its folder, with a **Play** button. When the game closes, you are back in the library.

- **Add a game:** Press **Add Game** and pick the game's folder, or a `.zip`, `.7z`, `.rar` or `Data.wolf` file. You can also drop it onto the window. The game is used where it is; nothing is copied.

- **Sidebar:** **All** shows every game, **Recent** the games you have played, and **Favorites** the ones you marked.

- **Grid or list:** The button next to the size slider switches between covers and a list. In the list, click a column heading (**Name**, **Last played**, **Saves**, **Engine**, **Location**) to sort by it, and click again to reverse. The **Size** slider changes how large the covers are.

- **Search:** Press `Ctrl+F` (`Cmd+F` on macOS) and type part of a title.

- **Game menu:** Right-click a game for **Play**, **Open Game Folder**, **Open Saves Folder**, **Add to Favorites**, **Edit Details...**, **Game Settings...**, **Export / Package...**, **Saves Manager...**, **Patch Manager...** and **Remove...**.

The library remembers its window size and position, the view, the cover size and the sort order.

Keyboard shortcuts of the library:

| Key | Action |
| :--- | :--- |
| Arrow keys, `Tab` | Pick a game |
| `Enter` | Play the picked game |
| `Ctrl+F` (`Cmd+F` on macOS) | Search |
| `F2` | Edit the details of the picked game (with none picked, open Settings) |
| `Delete` | Remove the picked game, after asking |
| `Escape` | Close the menu or sheet |

### Removing a Game, and Games That Moved

Removing a game you added with **Add Game** or by dropping it only takes it off the list. Its folder, its files, its saves and their [earlier copies](#earlier-copies-of-your-saves) are not touched. A game that lies in the `Games/` folder is different: removing it deletes it from there, with any saves inside it and their earlier copies. For an archive in `Games/`, the saves and copies kept beside it stay. The library says which of the two applies before it removes anything.

If a game's folder was moved, renamed or is on a drive that is not plugged in, its card says **Not found**. Plug the drive in, or remove the entry and add the game again. If the folder cannot be written to, the library warns you that the game could not save before it starts it.

### The Game Sheet: Saves and Patches

![A game's sheet on a computer: Play and the actions at the top, saves on the left and patches on the right](../images/game-sheet.png)

**Saves Manager...** and **Patch Manager...** in a game's menu open that game's sheet. It shows **Play** at the top, then **Favorite**, **Settings**, **Edit** and **Package**, then the game's saves and patches side by side. In a small window they are three tabs instead: **Saves**, **Patches** and **Details**. **Remove from library** and the game's location are at the bottom, or on **Details**.

Each save is listed by its name (**Save 1**, **Save 2**, ..., **Autosave**, **System data**) and when it was written. **Export** writes the saves to one `.zip` file, which the Android app can read too. **Import** restores a `.zip` or a folder of saves, after asking. The saves it replaces are kept in a `Save.backup` folder beside `Save` (for an archive, `<ArchiveName>.saves.backup`), and **Undo last import** brings them back.

A game folder reads and writes its own `Save` folder, so saves that came with it are there when you play. A game played from an archive keeps its saves in `<ArchiveName>.saves` instead. When the archive holds a `Save` folder and you have no saves for the game yet, **Play** asks once whether to import them.

#### Earlier Copies of Your Saves

Before a game writes over a save or another file in its `Save` folder, EasyWolf keeps the old one. For each file it holds the last 5 copies, and the newest copy of each of the last 3 days you played, so a game that saves every minute does not push out yesterday's save. A file that did not change makes no new copy.

Select a save in the sheet to see its **Earlier copies** and their dates; the newest save's are already open. **Restore** asks first, then puts that file back. The save you had is kept as a copy, so you can undo a restore the same way. Other saves stay as they are, including the **System data** (`System.sav`), which holds progress shared by all saves and has its own entry.

The copies are in a `Save.easywolf-history` folder beside `Save` (for an archive, `<ArchiveName>.saves.easywolf-history`). The game does not see them, **Export** and packaged games leave them out, and they are separate from the `Save.backup` an import makes. If a copy cannot be made, for example on a full disk, the game still saves. The web player keeps no copies.

Under **Patches**, **Add patch** takes a folder or a file, and each patch has an on/off switch and a menu (the three dots) with **Move up**, **Move down** and **Remove**. The game's own files are not changed. When two patches change the same file, the top one is used. Patches apply when you play the game from the library. See [Patching Games](../guides/game_patches.md).

### New Versions

When the library opens, EasyWolf asks GitHub for its latest release, at most once a day. When there is a newer one, a line below the games says **EasyWolf X is available**, with **View** (opens the release page in your browser) and **Dismiss** (that version is not named again; a later one is). With the keyboard, press `Down` from the last row of games to reach the line, then `Enter`. Pre-releases are not announced.

- **What is sent:** a plain request to `api.github.com` with the client name `EasyWolf-App`. No identifier, no game, nothing about you. As with any web request, GitHub sees your IP address.
- **Turn it off:** switch off **Check for Updates Automatically** in **Settings → System**. The **Check for Updates** button there still checks when you press it.
- **Never checked:** when a game is started directly, and in a packaged game.

## Step 3: Controls, Settings, and Hotkeys

### Default Controls

| Action | Primary Key | Alternate Key | Gamepad |
| :--- | :--- | :--- | :--- |
| **Move** | Arrow keys | Numpad `8`, `4`, `2`, `6` | D-Pad or Left Stick |
| **Confirm / Interact** | `Z` | `Enter` or `Space` | `A` button (bottom) |
| **Cancel / Menu** | `X` | `Esc` or `Backspace` | `B` button (right) |
| **Sub / Dash** | `C` | `Shift` | `X` button (left), `L1`, or `L2` |

Controllers (Xbox, PlayStation, Switch Pro, and Steam Deck built-in controls) work automatically. Controllers with vibration rumble briefly on menu and touch-assist cues while **Haptics** is enabled.

### The Quick Bar

With a mouse, move the pointer to the top of the game window and a small handle appears in the middle. Click it to open the quick bar: **Settings**, **Save**, **Messages**, **Fast** (fast-forward), **Skip** (text skip), **SUB**, and up to four extra keys the game uses. Click the handle again to close it. A closed handle goes away about two seconds after the pointer leaves the top or stops moving, and it never appears while you play with the keyboard or a controller. After a touch on a touchscreen, the handle stays on screen.

To turn the quick bar off, switch off **Quick Actions** under **Settings → Touch**.

### In-Game Hotkeys

| Key | Action |
| :--- | :--- |
| `F2` (or `Start` on gamepad) | Open or close the Settings window |
| `F4` | Cycle window scale (`1x`, `2x`, `3x`) |
| `F5` or `` ` `` | Hold or toggle fast-forward |
| `Page Up` | Message history (`Select` on a controller, the mouse's back button) |
| `Page Down` | Save anywhere (right stick press on a controller, the mouse's forward button) |
| `F11` | Toggle fullscreen |
| `F12` | Soft reset back to the title screen |
| `F1`, `F3`, or `F8` | Open the Engine Telemetry HUD (requires **Developer Mode** in **Settings → System**) |
| `F7` / `F9` | Open the Pictures HUD / Variables HUD (`Tab` cycles tabs; requires **Developer Mode**) |
| `Esc` | Close Settings or active overlay |

### Save Anywhere and Message History

**Save anywhere** keeps the exact moment you are in, in the middle of a message, a fight or a cutscene, without a save point. **Message history** shows what was said and which choices you took. The game stands still while either is open.

- **Save this moment** keeps it with a picture, the time and how long you have played. **Continue here** takes you back to it.
- Your 10 newest moments are kept, plus the last 3 kept automatically: EasyWolf keeps the point you are leaving each time you go back. They open only in EasyWolf, and an update can make them unreadable, so keep using the game's own saves too.
- Moments are apart from the game's own saves and do not replace them. A moment can stop opening after the game is updated or patched, so keep saving in the game too.
- Music starts its track again after you go back.
- The history holds the messages since you opened the game and is not written to disk. Some games draw their text as pictures, and it cannot be listed.

The **Settings → System** page opens both too. Moments are stored beside the game's `Save` folder, in `Save.easywolf-moments/`.

### Adjusting Settings (`F2`)

Press `F2`, press `Start` on a controller, or swipe three fingers down on a touchscreen to open Settings:

- **Controls:** Switch **Confirm Button** between Xbox (`A` confirms) and Nintendo (`B` confirms) under **Controller**, rebind Confirm/Cancel/Sub under **Keyboard**, or toggle touch pad options. Some games move Confirm and Cancel to other controller buttons. In such a game a controller follows the game, and **Confirm Button** exchanges the two.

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

Games you add in the library stay where they are. The library also lists every game in its own `Games/` folder: create one right next to the EasyWolf binary (portable mode), or use the one in your user data directory (`%LOCALAPPDATA%\easywolf\Games\`, `~/.local/share/easywolf/Games/`, or `~/Library/Application Support/easywolf/Games/`). The list of added games, the window settings and the patches are kept beside that folder.

### Engine Preferences (`settings.ini`)

- **Windows:** `%APPDATA%\EasyWolf\settings.ini`
- **Linux / Steam Deck:** `~/.config/easywolf/settings.ini` (or `$XDG_CONFIG_HOME/easywolf/settings.ini`)
- **macOS:** `~/Library/Application Support/EasyWolf/settings.ini`

> [!NOTE]
> For detailed telemetry metrics, picture z-order inspection (`F7`), and variable debugging (`F9`), see the [Diagnostics HUD & Telemetry Reference](../reference/diagnostics_hud.md).
