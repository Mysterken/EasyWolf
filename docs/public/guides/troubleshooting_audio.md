# Troubleshooting: Audio & Sound Quirks

Diagnose and resolve silent MIDI playback, browser autoplay muting, crackling audio, and music loop clicks.

<div class="trouble-entry">

## Silent MIDI Playback

**Symptoms:** Sound effects (`.wav`, `.ogg`, `.mp3`) play properly, but background music (`.mid`) is completely silent.

**Cause:** The MIDI synthesis engine failed to locate a valid General MIDI SoundFont bank (`.sf2`), or the specified SoundFont file path is invalid or unreadable.

**Fix:** EasyWolf includes an embedded fallback SoundFont (**microGM**), but if running custom stripped builds or if you want high-fidelity instruments:

1. **Install a System SoundFont Package:**
   - **Ubuntu/Debian:** `sudo apt-get install fluid-soundfont-gm` (installs to `/usr/share/sounds/sf2/FluidR3_GM.sf2`)
   - **Arch Linux:** `sudo pacman -S soundfont-fluid`
   - **Manual Download:** Download standard open GM SoundFonts such as [GeneralUser GS](https://schristiancollins.com/generaluser.php) or FluidR3.
2. **Set Environment Variable (Desktop):**
   ```bash
   export EASYWOLF_SOUNDFONT=/usr/share/sounds/sf2/FluidR3_GM.sf2
   wolf-desktop path/to/game
   ```
3. **Place in Game Directory:**
   Drop your SoundFont file directly into the game root or `Data/` folder named `soundfont.sf2`. The engine auto-discovers it on launch with high priority.
4. **Select in Android Settings:**
   On Android, open **Settings → Audio**, choose **Custom File** under **SoundFont**, and pick your `.sf2` bank (saved as `soundfont=file:<name>.sf2` in `settings.ini`). On desktop, use `EASYWOLF_SOUNDFONT` or place `soundfont.sf2` in the game folder.

</div>

<div class="trouble-entry">

## Browser Autoplay Audio Blocked

**Symptoms:** In the Live Web Player, the game renders and runs at 60 UPS, but there is zero sound until you click or press a key.

**Cause:** All modern web browsers (Chrome, Firefox, Safari, Edge) enforce an Autoplay Policy requiring a user gesture on the document before the WebAudio `AudioContext` is permitted to transition from `suspended` to `running`.

**Fix:** Click anywhere on the game canvas or tap any key. EasyWolf's web runtime listens for touch, mouse, and keyboard events and automatically resumes the audio context.

</div>

<div class="trouble-entry">

## Audio Buffer Underruns and Crackling

**Symptoms:** Audio crackles, stutters, or pops during intense map transitions or heavy CPU activity.

**Cause:** The system audio callback drained the stream faster than the host synthesizer could supply sample blocks, resulting in an audio buffer underrun.

**Fix:** Inspect telemetry and adjust OS scheduling priority:
1. **Inspect Audio Health via Telemetry HUD:**
   Press `F1` and `Tab` in `wolf-desktop` to reach the **Audio** tab. Check the live counters:
   - `Buffer (ms)`: Current device buffer latency (typically 4–12 ms on desktop).
   - `Latency (ms)`: Total hardware presentation latency.
   - `Underruns`: Count of dropped audio buffer frames.
2. **Adjust Process Priority & Power Profiles:**
   On Linux and Windows laptops, ensure CPU frequency governors are set to `performance` rather than `powersave` to prevent cores from downclocking during short silence periods.
3. **Avoid Heavy Desktop Compositors:**
   If running windowed mode on Linux with software compositing, try running in fullscreen mode (<kbd>F11</kbd>).

</div>

<div class="trouble-entry">

## Music Loop Boundary Clicking

**Symptoms:** An audible pop, click, or momentary silence gap occurs when background music loops back to the start.

**Cause:** The audio track's metadata tags (`LOOPSTART`, `LOOPLENGTH`) specify sample indices that do not align with acoustic zero-crossings, creating a sharp DC offset discontinuity between the loop end and loop start.

**Fix:** Rely on EasyWolf's loop crossfader or align loop tags to sample zero-crossings:
- EasyWolf's host audio engine caches encoded BGM tracks in memory (`Arc<[u8]>`, `BGM_CACHE_LIMIT = 4`) while keeping short SFX decoded in RAM (`Arc<[f32]>`, `SOUND_CACHE_LIMIT = 64`), applying micro-crossfades across sample boundaries to eliminate DC clicks.
- If authoring custom audio, ensure loop tags in Vorbis comments use sample counts rather than seconds:
  ```text
  LOOPSTART=176400
  LOOPLENGTH=3528000
  ```

</div>
