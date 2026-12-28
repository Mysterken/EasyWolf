# Troubleshooting & Common Pitfalls

Diagnose and resolve font issues, audio quirks, archive loading errors, and frame pacing stutter. For focused guides, see [Typography & Font Issues](troubleshooting_typography.md), [Audio & Sound Quirks](troubleshooting_audio.md), and [Package & Archive Mounting](troubleshooting_archives.md).

<div class="interactive-troubleshooting-matrix" id="trouble-matrix">
  <div style="font-weight: 700; font-size: 15px; margin-bottom: 8px;">Issue Finder</div>
  <div style="font-size: 13px; opacity: 0.85; margin-bottom: 12px;">Filter common symptoms to jump directly to the fix:</div>
  <div class="opcode-search-bar" style="margin-bottom: 10px;">
    <input type="text" id="trouble-search" class="opcode-search-input" placeholder="Search by error or symptom (e.g. 'tofu', 'Game.dat', 'silent BGM', 'stutter')...">
    <div class="opcode-filter-pills" style="margin-top: 8px;">
      <button type="button" class="opcode-pill active" data-tcat="all">All Issues</button>
      <button type="button" class="opcode-pill" data-tcat="text">Typography &amp; Text</button>
      <button type="button" class="opcode-pill" data-tcat="audio">Audio &amp; Sound</button>
      <button type="button" class="opcode-pill" data-tcat="archive">Archives &amp; Saves</button>
      <button type="button" class="opcode-pill" data-tcat="perf">Pacing &amp; Display</button>
    </div>
  </div>
</div>

<section class="trouble-section" data-section-category="text">

## Typography & Text Rendering

<div class="trouble-entry" data-category="text">

### Text displays as empty boxes or question marks

**Cause:** The game's `Game.dat` requests a Windows Japanese font (such as `MS Gothic` or `MS Mincho`) that is missing on Linux, macOS, or Android, and no system Japanese fallback font was found.

**Fix:**

- **Install system Japanese fonts (Linux):**
  - Debian / Ubuntu: `sudo apt install fonts-noto-cjk fonts-ipafont fonts-takao`
  - Arch Linux: `sudo pacman -S noto-fonts-cjk`

- **Bundle a font directly (any platform):** Drop any `.ttf`, `.otf`, or `.ttc` font file into the game folder, `fonts/`, or `Data/Font/` (or import a font patch on Android). Game-bundled fonts override system fonts automatically.

- **WSL:** EasyWolf automatically indexes Windows fonts from `/mnt/c/Windows/Fonts`.

See [Typography, Mojibake & Missing Glyphs](troubleshooting_typography.md) for details.

</div>

<div class="trouble-entry" data-category="text">

### Japanese or translated text looks garbled (mojibake)

**Cause:** WOLF RPG 2.x games encode filenames and text in Shift-JIS (`CP932`). Extracting a Japanese `.zip` archive with a non-Shift-JIS unzip tool corrupts filenames, or re-saving text in the wrong encoding breaks strings.

**Fix:**

- Extract the original `.zip` with Shift-JIS codepage support:
  ```bash
  7z x -mcp=932 game.zip
  ```

- Or open the `.zip` archive directly in EasyWolf without extracting (EasyWolf reads Shift-JIS archive entries automatically):
  ```bash
  wolf-desktop game.zip
  ```

</div>

</section>

<section class="trouble-section" data-section-category="audio">

## Audio & Sound Quirks

<div class="trouble-entry" data-category="audio">

### Sound effects play, but background music (BGM) is silent

**Cause:** The game uses Standard MIDI (`.mid`) music and a custom build or invalid custom SoundFont path left the MIDI synth without a valid `.sf2` bank.

**Fix:**

1. EasyWolf embeds the **microGM** General MIDI SoundFont by default. In **Settings → Audio** (`F2` on desktop, **Back** on Android), switch **SoundFont** back to **Built-in**, or select a valid `.sf2` file.

2. You can also drop `soundfont.sf2` directly into the game folder or `Data/`, or set `EASYWOLF_SOUNDFONT=/path/to/FluidR3_GM.sf2` on desktop.

See [Audio Loops, MIDI Silence & Codecs](troubleshooting_audio.md) for more audio fixes.

</div>

<div class="trouble-entry" data-category="audio">

### Web Player is silent until you click

**Cause:** Modern web browsers block audio playback until you click or tap the page (browser autoplay policy).

**Fix:** Click or tap anywhere on the game canvas once (or press a key) to unlock browser audio.

</div>

</section>

<section class="trouble-section" data-section-category="archive">

## Package & Archive Mounting

<div class="trouble-entry" data-category="archive">

### "Could not find game data" on launch

**Cause:** The folder you opened is one level too high (wrapping the actual game folder) or does not contain `Data/BasicData/Game.dat` or `Data.wolf`.

**Fix:**

- Point EasyWolf directly at the folder containing `Data/` (or `Data.wolf`), or at `Data/` itself.

- If packaging a web ZIP, create it with `python3 tools/zip_game.py path/to/game_folder/Data game.zip` (from a source checkout) so `Data/` sits at the archive root.

</div>

<div class="trouble-entry" data-category="archive">

### Custom-passphrased or protected game packages fail to open

**Cause:** The game package uses a custom creator passphrase, or uses WOLF RPG Editor Pro protection (which EasyWolf refuses; only keyless wrapped `.ttf.wolfx`, `.otf.wolfx`, and `.ttc.wolfx` fonts are decoded in RAM for rendering).

**Fix:** If the creator provided a hex passphrase, pass it at launch:

```bash
wolf-desktop --game-passphrase 0x1234ABCD path/to/game
# or
EASYWOLF_GAME_PASSPHRASE=0x1234ABCD wolf-desktop path/to/game
```

An optional local `keys.toml` adds to built-in archive parameters (`--keys-file` or `EASYWOLF_KEYS_FILE` on desktop, beside `game-passphrase.txt` on Android, or dropped in the Web Player). See [Package Mounting & Path Mismatches](troubleshooting_archives.md).

</div>

</section>

<section class="trouble-section" data-section-category="perf">

## Performance & Frame Pacing

<div class="trouble-entry" data-category="perf">

### Stutter or jitter on high-refresh displays (120 Hz, 144 Hz, 240 Hz)

**Cause:** Display refresh rate is not an even multiple of the fixed 60 updates-per-second (UPS) game simulation clock, a driver or compositor ignores blocking VSync, or the game window updates only at 60 Hz steps without sub-tick interpolation. By default `wolf-desktop` launches with `--tick-source auto` and `--frame-latency 1`: on integer-multiple displays where VSync blocks (such as 60, 120, or 240 Hz) it locks simulation ticks to presented vblank frames, and otherwise falls back to a 1 ms precision timer (with adaptive spin-wait) or low-latency tear-free Mailbox presentation when offered.

**Fix:**

- Check **Settings → Display**: keep **High-Refresh Interpolation** (`frame_interpolation`) and **Subpixel Smooth Scrolling** (`subpixel_scrolling`) enabled for smooth 120–240 Hz motion, or set **Smooth Camera Follow** (`camera_smoothing`) to `Subtle` or `Smooth` for eased camera tracking.

- Force Mailbox presentation (queues only the newest tear-free frame without blocking on VSync) if a driver misreports VSync timing:
  ```bash
  wolf-desktop --present-mode mailbox --frame-latency 1 path/to/game
  ```

- Force VSync-locked stepping (with a console notice if fallback triggers) or force the precision timer directly:
  ```bash
  wolf-desktop --tick-source vsync path/to/game
  # or
  wolf-desktop --tick-source timer --timer precise path/to/game
  ```

- Press `F11` to test borderless fullscreen mode.

</div>

</section>

<section class="trouble-section" data-section-category="perf">

## Diagnostic HUD & Bug Bundles

Press these shortcuts in `wolf-desktop` to inspect live engine state or capture a reproducible bug report (shortcuts marked **Developer Mode** require enabling **Developer Mode** under **Settings → System**):

- **`F1`, `F3`, or `F8`:** Open the **Engine** tab (tick rate, frame pacing, memory, and engine faults).

- **`F7` / `F9`:** Open the **Pictures** tab (z-order, coordinates, opacity, blend mode) or **Variables** tab (`Tab` cycles Engine → Pictures → Variables → Audio → Events).

- **`F6` / `.` *(Developer Mode)*:** Pause or resume simulation (`[PAUSED]` in the window title) and step one frame at a time while paused.

- **`Shift+F6` / `Shift+F7` *(Developer Mode)*:** Quick-save (`quicksave.ewstate`) and quick-load the running game state to retry a scene repeatedly.

- **`F10` *(Developer Mode)* (or the HUD's Bundle chip):** Save a one-click `.ewbug.zip` bug bundle (current state, 3–6 s pre-state, inputs in between, screenshot, report, and the save the game was loaded from with every input since) beside the log files and copy its path to your clipboard. **A bundle holds a copy of your save**, so check before you share one. For a bug that can be replayed: save shortly before it, load that save, make the bug happen and press `F10`, all within about a minute. Developers replay it with `cargo run -p wolf-tools --bin replay_state -- <game_dir> <bundle> --pre` (or `--from-start`), or open it in `wolf-desktop --load-state <bundle> --paused <game>`.

- **`Shift+F9` *(Developer Mode)*, start a test here:** For a game that saves only at fixed places. Walk to just before the bug, press `Shift+F9` (the title says `[TEST STARTED]`, or why not), make the bug happen, press `F10`. The key writes a save in memory, never into your `Save` folder, and loads it.

- **Copy / Report chips:** **Copy** puts the open tab on the clipboard as plain text. **Report** copies a sanitized summary (version, platform, compatibility profile, call stack, all tabs, recent faults, last 200 VM commands, and recent logs, with your home directory stripped). Where no clipboard is available, the text saves beside the logs (`easywolf-hud.txt` / `easywolf-hud-report.txt`), downloads in the browser, or opens the share sheet on Android.

- **Verbose terminal logs:**
  ```bash
  EASYWOLF_LOG=vm,var,xfer wolf-desktop path/to/game
  ```

</section>
