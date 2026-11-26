# Troubleshooting & Common Pitfalls

Quickly diagnose and resolve runtime errors, font discrepancies, audio quirks, package mounting issues, and presentation stutter in EasyWolf.

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#typography--text-rendering-issues">Typography & Text Rendering Issues</a></li>
    <li><a href="#audio--sound-quirks">Audio & Sound Quirks</a></li>
    <li><a href="#package--archive-mounting">Package & Archive Mounting</a></li>
    <li><a href="#performance--frame-pacing">Performance & Frame Pacing</a></li>
    <li><a href="#diagnostic-telemetry-hud">Diagnostic Telemetry HUD</a></li>
    <li><strong>Subsections:</strong>
      <ul>
        <li><a href="troubleshooting_typography.html">Typography, Mojibake & Missing Glyphs</a></li>
        <li><a href="troubleshooting_audio.html">Audio Loops, MIDI Silence & Codecs</a></li>
        <li><a href="troubleshooting_archives.html">Package Mounting & Path Mismatches</a></li>
      </ul>
    </li>
  </ul>
</details>

<div class="interactive-troubleshooting-matrix" id="trouble-matrix">
  <div style="font-weight: 700; font-size: 15px; margin-bottom: 8px;">🛠️ Rapid Issue Triage & Problem Finder</div>
  <div style="font-size: 13px; opacity: 0.85; margin-bottom: 12px;">Filter common runtime symptoms to find diagnostic steps and solutions immediately:</div>
  <div class="opcode-search-bar" style="margin-bottom: 10px;">
    <input type="text" id="trouble-search" class="opcode-search-input" placeholder="Search by error message, symptom (e.g. 'tofu', 'Game.dat', 'silent BGM', 'stutter')...">
    <div class="opcode-filter-pills" style="margin-top: 8px;">
      <button type="button" class="opcode-pill active" data-tcat="all">All Issues</button>
      <button type="button" class="opcode-pill" data-tcat="text">Typography & Text</button>
      <button type="button" class="opcode-pill" data-tcat="audio">Audio & Sound</button>
      <button type="button" class="opcode-pill" data-tcat="archive">Archives & Saves</button>
      <button type="button" class="opcode-pill" data-tcat="perf">Pacing & Display</button>
    </div>
  </div>
</div>

<section class="trouble-section" data-section-category="text">

## Typography & Text Rendering Issues

<div class="trouble-card" data-category="text">

### 🔤 Text displays as tofu / empty boxes (□□□) or question marks (???)

<div class="trouble-box trouble-diagnosis">
  <div class="trouble-box-label">🔍 Root Cause & Diagnosis</div>
  The game's <code>Game.dat</code> specifies a Windows Japanese typeface (such as <code>MS Gothic</code> or <code>MS Mincho</code>) that is not installed on non-Windows platforms (Linux, macOS, Android, Web), and no system CJK fallback was located.
</div>

<div class="trouble-box trouble-solution">
  <div class="trouble-box-label">💡 Actionable Solution</div>
  <ul>
    <li><strong>Option A (Install System Fonts):</strong> Install CJK font packages:
      <ul>
        <li>Debian / Ubuntu: <code>sudo apt install fonts-noto-cjk fonts-ipafont fonts-takao</code></li>
        <li>Arch Linux: <code>sudo pacman -S noto-fonts-cjk</code></li>
      </ul>
    </li>
    <li><strong>Option B (Zero-Config Embedding):</strong> Place any standard <code>.ttf</code>, <code>.otf</code>, or <code>.ttc</code> font file directly in the game folder, <code>fonts/</code>, or <code>Data/Font/</code>. EasyWolf automatically prioritizes game-bundled fonts over system fonts.</li>
    <li><strong>Option C (WSL / Dual-Boot):</strong> EasyWolf automatically indexes Windows fonts from <code>/mnt/c/Windows/Fonts</code> on WSL hosts.</li>
  </ul>
  <p>For advanced font discovery rules, see <a href="troubleshooting_typography.html">Typography, Mojibake & Missing Glyphs</a>.</p>
</div>

</div>

<div class="trouble-card" data-category="text">

### 🈶 Japanese or translated dialogue displays garbled characters (mojibake)

<div class="trouble-box trouble-diagnosis">
  <div class="trouble-box-label">🔍 Root Cause & Diagnosis</div>
  The game data files are encoded in <strong>Shift-JIS</strong> (<code>CP932</code>, standard in WOLF RPG 2.x), but an external unzipping tool stripped or converted the byte sequences to UTF-8 improperly, or re-saved text without a UTF-8 BOM.
</div>

<div class="trouble-box trouble-solution">
  <div class="trouble-box-label">💡 Actionable Solution</div>
  <ul>
    <li>Extract the original <code>.zip</code> using a Shift-JIS aware unpacker:
      <pre><code class="language-bash">7z x -mcp=932 game.zip</code></pre>
    </li>
    <li>Or run the raw <code>.zip</code> archive directly in EasyWolf without extracting—EasyWolf's internal VFS handles Shift-JIS container names automatically:
      <pre><code class="language-bash">cargo run -p wolf-desktop -- game.zip</code></pre>
    </li>
  </ul>
</div>

</div>

<hr/>

</section>

<section class="trouble-section" data-section-category="audio">

## Audio & Sound Quirks

<div class="trouble-card" data-category="audio">

### 🔇 Sound effects play, but Background Music (BGM) is silent

<div class="trouble-box trouble-diagnosis">
  <div class="trouble-box-label">🔍 Root Cause & Diagnosis</div>
  The game uses Standard MIDI (<code>.mid</code>) background music, and software synthesis cannot find a General MIDI soundbank.
</div>

<div class="trouble-box trouble-solution">
  <div class="trouble-box-label">💡 Actionable Solution</div>
  <p>EasyWolf embeds <strong>microGM</strong> (2.6 MB General MIDI soundbank) by default. If using custom builds without embedded assets:</p>
  <ol>
    <li><strong>Environment Variable:</strong>
      <pre><code class="language-bash">export EASYWOLF_SOUNDFONT=/path/to/FluidR3_GM.sf2
wolf-desktop path/to/game</code></pre>
    </li>
    <li><strong>Game Folder:</strong> Drop any General MIDI soundbank named <code>soundfont.sf2</code> directly into the game root or <code>Data/</code> folder.</li>
    <li><strong>In-Game Settings:</strong> Press <kbd>F2</kbd> (or <kbd>Start</kbd> on gamepad) to open the settings modal, select the <strong>Audio</strong> tab, and pick a custom <code>.sf2</code> soundbank.</li>
  </ol>
  <p>For more details, see <a href="troubleshooting_audio.html">Audio Loops, MIDI Silence & Codecs</a>.</p>
</div>

</div>

<div class="trouble-card" data-category="audio">

### 🔇 In Web Player, audio is silent until clicked

<div class="trouble-box trouble-diagnosis">
  <div class="trouble-box-label">🔍 Root Cause & Diagnosis</div>
  Modern web browsers block <code>AudioContext</code> emission until a user gesture occurs on the page (browser Autoplay Policy).
</div>

<div class="trouble-box trouble-solution">
  <div class="trouble-box-label">💡 Actionable Solution</div>
  Click anywhere on the Web Player canvas or press any key to unlock the audio context.
</div>

</div>

<hr/>

</section>

<section class="trouble-section" data-section-category="archive">

## Package & Archive Mounting

<div class="trouble-card" data-category="archive">

### 📁 "Error: Game.dat not found" on launch

<div class="trouble-box trouble-diagnosis">
  <div class="trouble-box-label">🔍 Root Cause & Diagnosis</div>
  The game folder structure is nested inside a subfolder, or files were zipped with a wrapper directory.
</div>

<div class="trouble-box trouble-solution">
  <div class="trouble-box-label">💡 Actionable Solution</div>
  <ul>
    <li>Ensure the target directory directly contains <code>Game.dat</code> (or <code>Data/BasicData/Game.dat</code>).</li>
    <li>Re-package the game archive cleanly from the root using <code>tools/zip_game.py</code>:
      <pre><code class="language-bash">python3 tools/zip_game.py path/to/game_folder game.zip</code></pre>
    </li>
  </ul>
</div>

</div>

<div class="trouble-card" data-category="archive">

### 🔐 Custom-passphrased game packages fail to open

<div class="trouble-box trouble-diagnosis">
  <div class="trouble-box-label">🔍 Root Cause & Diagnosis</div>
  The game package uses a custom creator-set passphrase, or uses WOLF RPG Editor Pro protection (which EasyWolf refuses; only keyless wrapped <code>.ttf.wolfx</code>, <code>.otf.wolfx</code> and <code>.ttc.wolfx</code> fonts are decoded in RAM for typography rendering).
</div>

<div class="trouble-box trouble-solution">
  <div class="trouble-box-label">💡 Actionable Solution</div>
  <p>If the game's creator supplied a passphrase, pass it via CLI or environment variable:</p>
  <pre><code class="language-bash">wolf-desktop --game-passphrase 0x1234ABCD path/to/game
# or
EASYWOLF_GAME_PASSPHRASE=0x1234ABCD wolf-desktop path/to/game</code></pre>
  <p>An optional local <code>keys.toml</code> adds to the built-in archive parameters: <code>--keys-file path/to/keys.toml</code> or <code>EASYWOLF_KEYS_FILE</code> on desktop, a <code>keys.toml</code> beside <code>game-passphrase.txt</code> on Android, or a drop or import in the web player.</p>
  <p>For package mounting checks, see <a href="troubleshooting_archives.html">Package Mounting & Path Mismatches</a>.</p>
</div>

</div>

<hr/>

</section>

<section class="trouble-section" data-section-category="perf">

## Performance & Frame Pacing

<div class="trouble-card" data-category="perf">

### ⚡ Stutter or jitter on high-refresh displays (120 Hz, 144 Hz, 240 Hz)

<div class="trouble-box trouble-diagnosis">
  <div class="trouble-box-label">🔍 Root Cause & Diagnosis</div>
  Display refresh rate is not an integer multiple of the 60 UPS simulation clock, causing presentation phase drift.
</div>

<div class="trouble-box trouble-solution">
  <div class="trouble-box-label">💡 Actionable Solution</div>
  <ul>
    <li>Switch presentation mode to <code>mailbox</code>:
      <pre><code class="language-bash">wolf-desktop --present-mode mailbox --frame-latency 2 path/to/game</code></pre>
    </li>
    <li>Lock simulation to display VSync:
      <pre><code class="language-bash">wolf-desktop --tick-source vsync path/to/game</code></pre>
    </li>
    <li>Press <kbd>F11</kbd> to enter borderless fullscreen mode.</li>
  </ul>
</div>

</div>

<hr/>

</section>

<section class="trouble-section" data-section-category="perf">

## Diagnostic Telemetry HUD

When diagnosing any runtime issue, press the function hotkeys in `wolf-desktop` to inspect live engine state:
- <kbd>F1</kbd>, <kbd>F3</kbd>, or <kbd>F8</kbd>: Opens the **Engine** tab (tick rate, frame pacing, memory, and engine faults).
- <kbd>F7</kbd>: Opens the **Pictures** tab (active picture slots, coordinates, opacity, and blend modes).
- <kbd>F9</kbd>: Opens the **Variables** tab (inspect live system and user variables).
- <kbd>Tab</kbd>: Cycles through Engine → Pictures → Variables → Audio → Events.
- <kbd>F6</kbd> / <kbd>.</kbd> *(Developer Mode)*: Pauses / resumes simulation (`[PAUSED]` in the window title) and steps exactly one frame per press while paused.
- <kbd>F10</kbd> *(Developer Mode)*: One-click **bug bundle**. Saves `easywolf-bug-<game>-<time>.ewbug.zip` beside the log files (the same folder as `easywolf-hud-report.txt`) and puts its path on the clipboard; the panel's **Bundle** chip does the same. It holds a savestate of the moment, one from 3 to 6 seconds earlier, the input in between, a screenshot and the report, so the bug can be replayed exactly: attach it to the issue. Developers replay it with `cargo run -p wolf-host --example replay_state -- <game_dir> <bundle> --pre`, or open it in the player with `wolf-desktop --load-state <bundle> --paused <game>`.
- <kbd>Shift</kbd>+<kbd>F6</kbd> / <kbd>Shift</kbd>+<kbd>F7</kbd> *(Developer Mode)*: Quick-save the whole running game to `quicksave.ewstate` and load it back, to retry a scene as many times as needed.
- The **Copy** chip in the panel's header puts the open tab on the clipboard as plain text (the Variables tab copies every non-zero variable — `V`, `Sys`, `S`, map-event `Self[0..10]`, and active Common Event `C[0..100]` — not just the page on screen). The **Report** chip copies one block for a bug report: version and platform, compatibility profile and full call stack, all tabs, extended picture details, recent faults, the last 200 VM commands/variable writes (when Developer Mode is enabled), and the last lines of the log, with your home folder hidden. Where the clipboard cannot be used the text is saved as `easywolf-hud.txt` or `easywolf-hud-report.txt` beside the log files (a download in the browser; the share sheet on Android).
- Enable verbose logging on the terminal:
  ```bash
  EASYWOLF_LOG=vm,var,xfer cargo run -p wolf-desktop -- path/to/game
  ```

</section>
