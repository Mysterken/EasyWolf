# EasyWolf 0.2.0

EasyWolf's menus are now in Japanese as well as English, the touch controls are
new, and you can save anywhere and read back a game's messages. The player is
also lighter. On Windows, Linux and macOS the game library behaves like a
computer program, and games made with WOLF RPG Editor 3.740 play with its
changes on every system.

## Menus in Japanese

- EasyWolf's menus and messages are now in Japanese as well as English. By
  default they follow your device's or browser's language; change it under
  **Settings → System → Language**, and it applies at once.
- The Japanese text has not been checked by a native speaker yet. The
  **訂正を送る** button under it opens a form on GitHub for corrections.
- Makers of packaged games can fix the language with `menu_language` under
  `[locked]` in `easywolf.toml`.

## New touch controls

- The direction pad is now one round disc that lights up in amber where you hold
  it. It shows the diagonals only in games that use them. It replaces the pad of
  nine boxes; if you picked the cross or a joystick in the settings, you keep it.
- The four action buttons are round, equal and placed as on a controller: **Z**
  below, **X** right, Shift (dash) left, **C** above. Shift sits next to **Z**
  because you hold it while walking. Buttons you moved in the layout editor stay
  where you put them; **Reset** there gives the new places. A game without a dash
  or a **C** leaves that place empty, so the other buttons stay where your thumb
  knows them. The pad and the buttons also rest where your hands are. Held
  sideways they stand about 8 mm from the sides of a phone and 11 mm from the
  bottom; upright, about 5 mm from the edges.
- **Settings → Controls → Button layout** chooses between **Standard** and
  **Confirm on the right** (**Z** right, **X** below).
  It moves the on-screen buttons only; **Confirm Button** is still the setting for
  a real controller. **Left-handed**
  swaps the pad and the buttons to the other side, with either one; the buttons
  keep their order.
- The layout editor has four presets, each with a small picture of your game:
  **Automatic**, **Simple** (pad, **Z**, **X**), **Dash stays on** (tap Shift once
  to keep running) and **Tap to walk** (no pad: tap where you want to go).
  Layouts and presets you saved before are unchanged.
- On a phone, each Settings tab shows its icon above its name, so all of them
  fit. In the layout editor, the top buttons stay clear of the camera hole.
- The quick bar now hangs from the middle of the top edge instead of the right
  side, where it could cover **X** on a phone held sideways. Tap its handle or
  pull it down to open it. It names each button, lights what is on, and no longer
  covers the game controls. When its buttons do not all fit, drag the row
  sideways; it fades at each edge that has more.
- With a mouse on Windows, Linux and macOS, move the pointer to the top of the
  window to bring up the handle, and click it. The handle goes away again after
  about two seconds, and playing with keys or a controller never shows it.

## Save anywhere

- Keep the exact moment you are in, without a save point, and come back to it.
  Your 10 newest moments are kept, plus the last 3 kept automatically.
  They open only in EasyWolf, and an update can make them unreadable, so keep using the game's own saves too.
- **Message history** shows what was said and which choices you took.
- Open them with **Page Down** and **Page Up**, the right stick and **Select**
  on a controller, the mouse's side buttons, the **Save** and **Messages**
  buttons of the quick bar, or **Settings → System**.
- Makers of packaged games can turn each off with `save_anywhere` and
  `message_history` under `[ui]`.
- In the browser, the quick bar has clear letters instead of pixel ones, and
  an open menu follows the page when its size changes.

## Lighter

- On computers the player takes much less graphics memory: in three measured
  games on one Windows PC, 43 to 88 MiB during play where 0.1.0 took 132 to 205.
  A screen where nothing moves no longer keeps the graphics card busy.
- The library opens sooner with many games, and most of all with Japanese
  titles.
- Games start a little sooner, most of all those that bring their own fonts (in
  one, 153 ms to the window where 0.1.0 took 198).
- On Android and on computers, long sound effects no longer pause the game while
  they load, and take far less memory.
- One of the measured games peaked at 188 MiB of memory with the graphics card
  and 121 MiB with software drawing, where 0.1.0 took 243 and 179.
- Full figures, also where the original player is still ahead, are on the
  [benchmarks page](https://github.com/Mysterken/EasyWolf/blob/master/docs/public/benchmarks.md).

- On Android the library and the settings menu take less memory, and a game
  drawn with the phone's own Japanese font no longer keeps a copy of it (about
  30 MB).
- On Android the library appears at once, however many games it holds: it shows
  the list as you left it and checks it for added, removed or changed games
  meanwhile. Listing the games is also much quicker on every system.
- On Android, scrolling the settings opened from the library is much smoother.
- On Android a game starts sooner: the graphics are set up while it is read, and
  what the graphics driver prepares is kept for the next time.
- A playing game uses less processor time where it shows a video or plays
  music: in the rain scene at the start of one measured game, on one Android
  phone, 77 % of a processor core where the same build took 93 % before.
- On Android 13 and later, on screens of 90 Hz and more held sideways, title
  screens run more evenly, and so does walking when **High-Refresh
  Interpolation** is off: fewer pictures stay on the screen too long. Measured on
  one 120 Hz phone. This also holds with the phone held upright.
- Scenes with several large overlapping pictures, such as rain, draw faster.

## Fixed

- A dialogue box meant to open above the speaking character no longer sits on top
  of them. Events can now read which picture a character is drawn with, which
  games use to measure how tall the character is.
- Some games show a mark such as "NEXT" under a finished line of dialogue. It now
  appears; the game asks whether that picture is already on its way, and EasyWolf
  said no and kept starting it over.
- In some games made for WOLF RPG Editor 2, the hero could arrive on a new map
  and be unable to move. Tiles left over from a larger tile set were taken for
  walls; the game's own player lets you walk over them.
- A zipped game with many thousands of files starts in seconds. One with 40,000
  took well over a minute before its first picture.
- A game with no `Game.exe`, or a renamed one, shows its own icon again, also
  when it is zipped. The library reads a zipped game's icon only once.
- With auto-rotate off, a game on Android now turns over when you hold the phone
  the other way round. It stays in landscape.
- In a game that moves its gamepad Confirm and Cancel to other buttons, one
  press of a key, an on-screen button or a controller no longer counts as both.
  On a first start, Z could cancel and confirm at once, and menus were hard to
  use until the game was restarted. A controller now does in such a game what
  the game asks, so B can be Confirm; the **Confirm Button** setting exchanges
  the two.
- An icon or picture that a game keeps in a variable and shows later is drawn
  again. Some showed as stray text such as "n/RB.png".
- On Android, a button you are holding stays the same button while EasyWolf
  learns which buttons a new game needs. A finger on Shift could turn into Y
  and open the game's menu.
- On Android, EasyWolf no longer stops answering ("EasyWolf isn't responding")
  when the system rebuilds its screen, for example after a theme change. Most
  changes, the font size among them, no longer rebuild it. When one still does,
  EasyWolf starts again at the library, and a running game loses what you had
  not saved.
- Text and windows that slide onto the screen keep all their letters, numbers
  and sides. When the graphics card draws, some could stay missing from a menu
  until it was drawn again.
- Your volume, key and screen filter settings stay after a game returns to its
  title screen or restarts itself. They were set back to the defaults and could
  be saved that way. After a restart, touch menus, no clip and the memory limit
  for pictures on phones stay as well.
- A game that EasyWolf stops because it reads protected data now says why,
  instead of closing without a word.
- The edge around smoothed text (`\E`) is as heavy as the original's: at 1 and
  4 pixels wide it now fills the corners and no longer turns faint along soft
  letter edges.
- Smoothed letters and numbers no longer stand a pixel to the right of where
  the original draws them. This affects the text of most games.
- Text moved up or down with `\my` or `\ay`, such as the numbers on a status
  panel, stands where the original puts it. In most games made before editor
  3.678 these lines were a few pixels too low or too high.
- In games made with editor 2.x, a moved picture still stays attached to the
  map after F12 or a return to the title.
- On Windows, Linux and macOS, music and video sound recorded at another rate
  than your device plays no longer has a tiny break just after it starts.
- The video decoder is updated: some MP4 videos that were refused or showed
  wrong pictures now play correctly.
- **Edit Details** saves a game's new title, version and icon, and **Change
  Icon** opens a picker for an image.
- **Game Settings** opens the settings of that game, which apply when you play
  it from the library.
- **Favorites** are kept, and the Favorites filter shows them.
- **Add Game** opens your system's file picker for a game folder or a game
  archive.
- The library window fits the screen it opens on. On a small or portrait
  screen it no longer opens partly off the edge.
- Calculations with real numbers give the same result as the editor's own
  player: 115% of 100000 is 115000, not 114999.
- **Variable Operation+** reads the right screen position of a shaking
  character, and the right columns, rows, picture number and opacity.
- **Variable Operation+** answers "passable (tiles and events)" like the
  original in 3.x games when an event stands or moves between tiles: an event is
  one tile wide from its own position, and without "1x1 Hitbox" newer games
  count only the half row at its feet.
- A packaged game no longer carries the maker's own saves: `--pack`, the
  Export sheet, the packager image and the packaging scripts leave every `.sav`
  file out, name the ones they left out, and
  never pack EasyWolf's signing key, backups or settings files. To ship a save,
  such as a starter save, use `--include-saves` or **Include Save Files**.

## Games made with editor 3.740

- The option "get the value without effect correction" works.
- An event half a step off a map edge no longer blocks the opposite edge.
- **Variable Operation+** reads whether a character has a fixed direction and
  whether it is drawn above characters.

## Linux starts on more systems

- The AppImage now brings the X11 keyboard library. On a system without it,
  0.1.0 crashed at start.
- The other Linux downloads still use the system's library. When it is missing
  they now name it and stop: install `libxkbcommon-x11-0` (Debian, Ubuntu) or
  `libxkbcommon-x11` (Fedora, Arch).
- The Linux downloads are built on Ubuntu 22.04 and need glibc 2.35 or newer.
  0.1.0 was built on Ubuntu 24.04.

## A message when a new version is out

- When a newer release is out, the library says so on one line below the games,
  on Android and on computers, with **View** and **Dismiss**. A dismissed
  version is not named again.
- The Windows, Linux and macOS player now asks GitHub for the latest release
  too, at most once a day when the library opens, and from **Check for
  Updates** in Settings > System. The request carries nothing about you. Turn
  off **Check for Updates Automatically** to stop it.

## Larger text on phones and scaled screens

- Text in the launcher and the settings was drawn smaller than designed on
  phones and on screens scaled above about 150 %, and stopped growing there. It
  is now drawn at its intended size.
- A long title in Japanese is no longer cut off at the sides. It takes a second
  line where there is one and ends with "…".
- Japanese in game titles, save names and the quick bar is drawn with the
  system's Japanese font on Windows, Linux, macOS and Android. It was drawn in
  a blocky 8×8 font. Where the system has no Japanese font, nothing changes, and
  the browser player is as before.

## Bold headings

- Headings are drawn bold: the game's title, **Play**, **Saves** and **Patches**,
  save names, the selected tab, and the titles of dialogs and settings pages.

## A new game sheet

- A game's sheet was redrawn. **Play** is at the top, and the actions are
  buttons under it.
- Saves and patches are shown at once: side by side in a large window, and as
  the tabs **Saves**, **Patches** and **Details** on a phone or in a small
  window.
- Each save is listed by name (**Save 1**, **Autosave**, **System data**) with
  its date and its earlier copies.
- A patch's three dots move it up or down or remove it.
- The keyboard and a controller reach everything on the sheet, and faint text is
  easier to read.
- A notice, such as a restored save, now shows above the sheet instead of
  behind it.

## Earlier copies of your saves

- EasyWolf now keeps an earlier copy of a save before a game writes over it, on
  Android and on computers: the last 5 copies of each file, and the newest of
  each of the last 3 days you played.
- A game's sheet lists them under each save, and **Restore** brings one back
  after asking. The save it replaces is kept as a copy too.
- The copies are stored outside the game's `Save` folder, and no packager takes
  them. The web player does not keep them.

## Games no longer share saves

- Games whose folder names EasyWolf could not tell apart, such as two named only
  in Japanese, kept one set of saves, settings, details and patches between
  them. Each now has its own.
  Two folders with the same title are still one game and share them, on purpose.
- If you already have such games, each starts from a copy of what they shared,
  and the shared files are left as they are. A game that was alone under its
  name is not touched.
- If a copy cannot be made, for example on a full phone, that game goes on using
  the shared files as before. EasyWolf tries again each time it lists your games.
- Going back to 0.1.0 shows the shared files as they were when you updated.
  What you saved since is not shown there, and comes back when you update again.

## A game that came with saves

- A game with saves of its own in its `Save` folder now asks once whether to
  import them. On computers this applies to games played from an archive; a game
  folder already uses its own saves.

## A new loading screen

- A game that takes a moment to start shows its picture, its title and a moving
  bar. A game that starts quickly shows nothing in between. On a computer the
  library stays up with it until the game is ready.
- Starting a zipped game no longer holds up the screen while the saves it came
  with are looked for.

## Home screen shortcuts on Android

- **Home screen** in a game's sheet puts an icon with the game's picture
  and title on your phone. Tapping it goes straight to that game.
- If another game is running, EasyWolf asks before leaving it.
- Removing a game turns its icon off; adding it again turns it back on.

## More games on screen

- The library's tiles are smaller and each icon fills most of its tile, so more
  games fit on screen.

## New on computers

- A new library layout: a sidebar (**All**, **Recent**, **Favorites**), a bar
  with the selected game's last play, saves and **Play**, a cover size slider,
  and a list view whose columns sort when clicked.
- Click selects a game, double-click or `Enter` plays it.
- **Add Game** uses a game where it is instead of copying it. Removing such a
  game only takes it off the list; your folder is not touched.
- **Open Game Folder** and **Open Saves Folder** in a game's menu.
- Saves and patches in the game's sheet, as on Android.
- When a game closes, you are back in the library.
- The library remembers its window, view, cover size and sort order.
- With software drawing, a screen that does not change is no longer copied to
  the window again. In a maximised window, a still scene can use about half as
  much processor time.
- Right-click a game for its menu.
- Cards and buttons light up under the pointer.
- Cards keep their size: a wider window shows more of them.
- `Ctrl+F` (`Cmd+F` on macOS) searches. After picking a game with the arrow
  keys, `F2` edits its details and `Delete` removes it, after asking.
- The export sheet calls the quick bar **Quick Actions**, as Settings does.

## Bug bundles

- A bug bundle (`F10` on desktop with Developer Mode on) now also holds the save
  the game was loaded from and every input since, so a bug can be replayed from
  that save. **It holds a copy of your save**: check before you share one.
- For a bug to be replayable: save shortly before it, load that save, make the
  bug happen and press `F10`, all within about a minute.
- Where a game only saves at fixed places, `Shift+F9` (Developer Mode) starts a
  test from where you stand: it saves in memory, loads at once, and the next
  bundle replays from there. Your `Save` folder is not touched.

## Docker packager

- The image no longer contains Google's Android tools, and is much smaller.
- `--target android` puts your game into the Android app of this release,
  downloaded from GitHub on the first package. Keep it with `-v easywolf-cache:/cache`.
- It signs with `--android-key` (a P-256 PEM key), or with a key it makes and
  keeps in `signing-key/` in your game's folder. Back that folder up and do not
  share it. A Java keystore is no longer read.

## In the browser

- In 0.1.0, making a web version of your game from the source on Linux or macOS, or with the
  Docker packager, stopped with "Permission denied". It works now.
- The web player no longer copies the settings and diagnostics layer to the screen when
  nothing in it changed. Games run faster, most of all on slower devices.
- A large game played straight from its `.zip` could fail to start in Chrome with
  "Failed to fetch". It now starts.
- A web build made from a game folder left out the game's MP3 and WAV sounds, so it played
  without them. They are in now; such a build is larger to download.
- A still picture is no longer sent to the screen again.
- When the browser took the graphics away and gave them back while the settings were open,
  the game behind them stayed black. It is drawn again.
- A web build made from a game folder is kept by the browser between visits: unchanged
  files are not downloaded again, except ones too large for the browser to keep. Run the build
  again after changing the game's files.

## Download

The files are the same as in 0.1.0; see
[the release page](https://github.com/Mysterken/EasyWolf/releases/latest).

## Report a problem

Open an issue on the
[GitHub issue page](https://github.com/Mysterken/EasyWolf/issues/new/choose).
Say which game and which EasyWolf version (Settings > System), what you did,
what you saw, and what you expected. Attach the log file if you can
(Settings > System > Export Logs). Please do not upload game files.
