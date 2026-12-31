# Android Player & Handhelds Quickstart

Play WOLF RPG Editor games natively on Android phones, tablets, and dedicated gaming handhelds (such as Retroid Pocket, AYN Odin, and Anbernic devices) with touch gestures, a live in-game touch layout editor, and USB/Bluetooth controller support.

**Before you start:** WOLF RPG Editor 3 (3.00 to 3.73) and 2 (2.00 to 2.29) games are supported, 1.x games are not tested, games with Pro protection are not supported, and the macOS version is untested. Few games have been played to the end so far, so keep copies of your saves.

## Step 1: Install the Android App

1. Download [`easywolf-android.apk`](https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-android.apk) (for 64-bit Android devices) on your phone, tablet, or handheld.
2. Open the downloaded `.apk` file. If Android asks, tap **Settings** and enable **Allow from this source** for your browser or file manager.
3. Tap **Install**, then open EasyWolf.
4. When prompted on first launch, grant storage permission so EasyWolf can scan games placed in `EasyWolf/Games/`.

> [!NOTE]
> Want to package a single game into its own standalone APK with its own title and icon? You do not need the Android SDK: follow [Package Your Game](package_your_game.md) using the EasyWolf desktop app.

## Step 2: Add Games to Your Library

You can add games in two ways:

- **Tap Add Game in the launcher:** Pick a game folder or a `.zip`, `.7z`, or `.rar` archive using Android's file picker. `.zip` games can play directly or be extracted later; `.7z` and `.rar` archives are unpacked into a game folder on import before playing.

- **Copy games into `EasyWolf/Games/`:** Place unpacked game folders (containing `Data/` or `Data.wolf`) or `.zip` archives straight into `EasyWolf/Games/` in shared storage. Unpacked folders start fastest and use the least RAM, especially for games packed into `.wolf` archives.

You can unpack a `.zip` game in place later from its card menu (**Extract Game**), which keeps your saves, patches, and favorites intact. Newly imported games show a green dot until you launch them, and importing an update for an existing game lets you **Update / Replace** while keeping your saves and patches.

### Using the Game Library Launcher

Every time you open EasyWolf (or return from a game with a two-finger hold), the **Game Library** launcher manages your collection:

- **Search, Filter, and Sort:** Filter titles with the search box, toggle between **ALL** and **FAVORITES**, or change the sort order (title, recent, favorites first, most saves, or most patches).
- **Add Games & Card Indicators:** Tap **Add Game** to import via **Pick Game Folder** or **Pick Archive (`.zip` / `.7z` / `.rar`)**. Archives that must be unpacked before first launch display a **TAP TO INSTALL** label; newly added ready games show a green dot until first launch.
- **Game Sheet (⋮ or Long-Press on a card):** **Play** (or **Install** for an archive that has to be unpacked first), the actions under it, and three tabs.
  - **Extract** (for a `.zip` game) unpacks it, so the game starts faster.
  - **Favorite**, **Settings** (display, controls, speed and fonts for this game), **Edit** (title, version and icon), **Package** and **Home screen**, an icon on your phone's home screen that [starts this game directly](#home-screen-shortcuts).
  - **Saves** tab: each save with its date. **Import**, **Export** and **Undo last import**, and the [earlier copies](#earlier-copies-of-your-saves) of each save.
  - **Patches** tab: add translations or mods with **Add patch**, switch them on and off, and use a patch's three dots to **Move up**, **Move down** or **Remove** it. When two patches change the same file, the top one is used. **Reset to original** turns them all off.
  - **Details** tab: version, engine, controls, location and **Remove from library**. Saves and their earlier copies are kept, and adding the game again finds them.

  <img src="../images/game-sheet-phone.png" alt="A game's sheet on a phone: Play, the actions, and the Saves tab" width="270">

### Home Screen Shortcuts

Open a game's card menu and choose **Add to Home Screen**. Android asks you to confirm, then puts an icon with the game's picture and title on your home screen. Tapping it goes straight to the game: the library does not show on the way. A game that takes a moment to start shows its picture, its title and a moving bar, from its icon and from the library alike. Your home screen app may add a small EasyWolf mark to the icon. The row is missing where your phone or its home screen app cannot take shortcuts, and packaged games do not have it.

- **Leaving the game** works as usual and takes you back to the library.
- **Another game is running:** EasyWolf asks before leaving it, because progress since your last save is lost.
- **Removed games:** removing a game turns its icon off, and Android says why when you tap it. Adding the game again under the same folder or file name turns it back on.
- **Moved or renamed games:** if you move or rename the folder yourself, the icon opens the library with a message.

Games with folder names in Japanese, or names that look alike, each get their own icon.

### New Versions

When the app opens its library, it asks GitHub for the latest release, at most once a day. When there is a newer one, a line below the games says **EasyWolf X is available**, with **View** (opens the release page in your browser) and **Dismiss** (that version is not named again; a later one is). With a controller, press down from the last row of games to reach the line, then `A`. Pre-releases are not announced.

- **What is sent:** a plain request to `api.github.com` with the client name `EasyWolf-App`. No identifier, no game, nothing about you. As with any web request, GitHub sees your IP address.
- **Turn it off:** switch off **Check for Updates Automatically** in **Settings → System**. The **Check for Updates** button there still checks when you press it.
- **Packaged games** have no library and never check.

## Step 3: Controls, Touch Layout Editor, and Gamepads

### Touch Gestures

You can play with touch alone, with an on-screen gamepad, or with both at once:

| Gesture | What It Does |
| :--- | :--- |
| **Single tap** | Advances dialog, picks a choice, walks to a tapped map tile, or selects an item in a custom menu (tap again to confirm). In mouse-driven games, quick tap clicks, resting a finger holds left-click, and long-press right-clicks. |
| **Single-finger drag** | Moves the menu cursor without confirming (or drags the mouse cursor in mouse-driven games). When **Settings → Controls → Layout** is set to **Off**, dragging on the map steers your character with an invisible joystick. |
| **Double tap on map** | Walks to that tile while holding **Sub / Dash** (runs in games that dash on `Sub` / `Shift`). Change this in **Settings → Touch → Tap-to-Walk Dash** (`Off`, `Double-Tap`, or `Auto Far`). |
| **Tap in a black bar** | Advances dialog without covering the text box. |
| **Two-finger tap** | Cancel / open menu (`X`), or right-click in mouse-driven games. |
| **Two-finger vertical drag** | Scroll mouse wheel up or down. |
| **Two-finger hold (2 seconds)** | Return safely to the game library. |
| **Three-finger swipe down** | Open Settings (can also use the Android **Back** button). |
| **Three-finger tap** | Toggle the Diagnostics HUD (`F1`; requires enabling **Developer Mode** in **Settings → System**). |

Fine-tune touch gestures in **Settings → Touch**:

- **Menu Tap Probing** (on by default): Tapping a game-drawn menu locates the item under your finger. Turn off for plain Confirm taps.

- **Margin Tap to Advance** (on by default): Tapping the black borders advances dialog.

- **Swipe Sensitivity** (`4 mm` to `16 mm`, default `8 mm`): Distance required for one menu step.

- **Quick Actions** (on by default): A small handle at the middle of the top edge. Tap it or pull it down to open it; tap the handle again or push up to close it. It holds **Settings**, **Save**, **Messages**, **Fast** (fast-forward), **Skip** (text skip), **SUB**, and up to four extra keys the game uses. It stays open after **Fast** or **Skip** and closes when you open Settings, Save or Messages. It shows with or without the on-screen gamepad. On a phone held upright, the game picture starts below the handle and the camera hole when there is room under it. To hide the handle, turn off **Settings → Touch → Quick Actions**, or do the same in one game's **Game Settings**.

### On-Screen Gamepad and Live Touch Layout Editor

The gamepad is a round direction pad and four round buttons placed as on a controller: **Z** below, **X** to the right, Shift to the left and **C** above. **Settings → Controls → Button layout** swaps **Z** and **X** (**Confirm on the right**); this moves the on-screen buttons only, not a controller's. **Left-handed** swaps the pad and the buttons to the other side; the buttons keep their order. A held direction lights up in amber. In games that move in eight directions the pad also shows the diagonals.

By default, EasyWolf shows a D-pad (bottom-left) and `Z` (Confirm), `X` (Cancel), `C` (Sub), and `Shift` (Dash) buttons (bottom-right), which auto-hide when a physical controller or keyboard is active.

Open **Settings → Controls** while playing to customize your setup:

- **Customize Touch Layout:** Pauses the game and opens the live layout editor directly over the game screen. Drag any button or D-pad to move it, enable **Snap** for grid alignment, tap any control to change its target key, **Hold / Toggle** latching, custom label, **Circle / Pill** shape, size, or opacity, or tap **+ Add** / **Delete**.

- **Portrait and Landscape layouts:** Rotate your phone inside the editor to arrange separate **Portrait** and **Landscape** layouts before saving.

- **Presets:** Choose **Automatic** (the buttons this game uses), **Simple** (the pad, **Z** and **X**), **Dash stays on** (tap Shift once to keep running, tap again to stop) or **Tap to walk** (no pad: tap where you want to go), or save your own named presets. Custom layouts save per game in `<game>.controls.toml`.

- **Control Type:** **Automatic**, the default, is a round pad that shows the diagonals only in games that use them. You can also pick **4-Way**, **8-Way**, **Joystick**, or **Dynamic Joystick** (anchors wherever your thumb lands).

<img src="../images/android-editor.png" alt="The touch layout editor over the paused sample game, in landscape" width="600">

*Sample game of WOLF RPG Editor, by SmokingWOLF*

### Physical Controllers and Android Handhelds

USB-C and Bluetooth controllers (Xbox, PlayStation, Switch Pro, 8BitDo, GameSir, and built-in handheld controls) work automatically, including controllers whose D-pad reports as an analog hat axis.

| Controller Button | Default Action |
| :--- | :--- |
| **D-Pad / Left Stick** | Move (also navigates launcher and settings with hold-to-repeat) |
| **A (South)** | Confirm / Interact (`Z`) (swap with `B` in **Settings → Controls → Confirm Button**) |
| **B (East)** | Cancel / Menu (`X`) |
| **X (West)** | Sub / Dash (`C` / `Shift`) |
| **L1 / R1** | Page Up / Page Down in menus |
| **Start** | Open or close Settings |
| **Select** | Message history |
| **Right stick press** | Save anywhere |

Some games move Confirm and Cancel to other controller buttons. In such a game a controller follows the game, and **Confirm Button** exchanges the two.

A button you rebound keeps the job you gave it.

**Per-Game Gamepad Remapping:** Open **Settings → Controls → Gamepad Remapping** while playing to rebind any controller button to game-detected keys, core actions, any keyboard key (`A–Z`, `0–9`, `F1–F12`, `Space`, `Tab`, `LCtrl`, etc.), WOLF RPG virtual pad buttons (`P1–P15`, used by games that check extra controller slots), **Fast-Forward**, or **Settings**. Tap **`+ Add Key`** to pick or type/press a key, then press the controller button you want to assign, with optional **Hold / Toggle** latching.

### Save Anywhere and Message History

Tap **Save** or **Messages** on the quick bar, or open **Settings → System**. Back closes the panel.

**Save anywhere** keeps the exact moment you are in, in the middle of a message, a fight or a cutscene, without a save point. **Message history** shows what was said and which choices you took. The game stands still while either is open.

- **Save this moment** keeps it with a picture, the time and how long you have played. **Continue here** takes you back to it.
- Your 10 newest moments are kept, plus the last 3 kept automatically: EasyWolf keeps the point you are leaving each time you go back. They open only in EasyWolf, and an update can make them unreadable, so keep using the game's own saves too. On an upright screen, swipe a panel down by its top edge to close it.
- Moments are apart from the game's own saves and do not replace them. A moment can stop opening after the game is updated or patched, so keep saving in the game too.
- Music starts its track again after you go back.
- The history holds the messages since you opened the game and is not written to disk. Some games draw their text as pictures, and it cannot be listed.

Moments stay in the app's private storage and are not part of **Export ZIP**.

## Step 4: Backing Up and Moving Saves

EasyWolf reads and writes the same `.sav` files as Windows `Game.exe`, on Android, on desktop, and in the Web Player. For some games, mostly v3, a save from a game you started in EasyWolf opens only in EasyWolf, not in `Game.exe`. Keep a copy of important saves before moving them.

- **Exporting and importing saves:** Open any game's card in the EasyWolf library and use **Export ZIP** to save a backup of its `.sav` files, **Import Saves** to bring in `.sav` files from your PC or browser, or **Undo Last Import** to restore the automatic backup made before an import.

- **Where your saves are:** EasyWolf keeps every game's saves in its own private app storage, however you added the game: with **Add Game**, by copying it into `EasyWolf/Games/`, or as a packaged app. File managers and other apps cannot see that storage.

- **A game that came with saves** asks the first time you play it: "This game came with 3 saves. Import them?" **Import** copies them into EasyWolf and then starts the game; the files in the game's folder are not changed. **Not now** starts the game without them and is not asked again; **Import Saves** still brings them in. This applies to a `Save` folder in a game you copied into `EasyWolf/Games/` or added with **Add Game**. It is not asked when EasyWolf already has saves for that game. A game added with 0.1.0 by **Add Game** did not keep its `Save` folder, so it has nothing to offer.

- **Games with alike folder names** have their own saves and settings, including folders named only in Japanese. In 0.1.0 such games could share one set. After the update, each of them starts from a copy of the shared saves, settings, details and patches, so you may see another game's saves in the list. The shared files are not deleted. If a copy cannot be made, for example on a full phone, that game goes on using the shared files, and EasyWolf tries again each time it lists your games. Free some space and reopen the app.

- **Removing a game from the library** keeps its saves. Add it again under the same folder or file name to find them.

> [!WARNING]
> Uninstalling EasyWolf, or clearing its data in Android's settings, deletes every save and every earlier copy. Games you put in `EasyWolf/Games/` stay, but their saves do not. Use **Export ZIP** first. A packaged game has no **Saves Manager**, so its saves go with the app.

### Earlier Copies of Your Saves

Before a game writes over a save or another file in its `Save` folder, EasyWolf keeps the old one. For each file it holds the last 5 copies, and the newest copy of each of the last 3 days you played. A file that did not change makes no new copy.

Open the game's **Saves Manager** to see the list under **Earlier copies**, with slot and date. **Restore** asks first, then puts that file back. The save you had is kept as a copy, so you can undo a restore. Other slots stay as they are, including the system data (`System.sav`), which holds progress shared by all slots and has its own entries in the list.

The copies are not part of **Export ZIP** and are separate from the backup that **Undo Last Import** uses. If a copy cannot be made, for example on a full phone, the game still saves. The web player keeps no copies.

## Common Android Issues

| Problem | Fix |
| :--- | :--- |
| **Games in `EasyWolf/Games/` do not show up** | Open Android **Settings → Apps → EasyWolf → Permissions** and enable **All files access**, or import the game using **Add Game** in the launcher. |
| **Missing characters or boxes in Japanese text** | EasyWolf ships built-in Japanese font fallbacks (Shinonome and Noto Sans JP). If a game uses a custom font that renders poorly, import a font patch via the game's card (**Patches**) or place a `.ttf`/`.otf` in `EasyWolf/Games/<GameName>/Patch/Font/` (see [Typography & Font Overrides](../guides/patches_fonts.md)). |
| **No audio or crackling** | Check that your device is not muted and check the Master / BGM / SE sliders in **Settings → Audio**. |
| **Customize Touch Layout option is missing** | That option only appears while a game is running, and is hidden automatically if a standalone packaged game locks virtual touch pads off. |
