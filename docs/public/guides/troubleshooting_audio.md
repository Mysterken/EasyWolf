# Troubleshooting: Audio & Sound Quirks

Diagnose and resolve silent MIDI playback, crackling audio, and loop timing desync.

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#silent-midi-playback">Silent MIDI Playback</a></li>
    <li><a href="#browser-autoplay-audio-blocked">Browser Autoplay Audio Blocked</a></li>
    <li><a href="#audio-buffer-underruns-and-crackling">Audio Buffer Underruns and Crackling</a></li>
    <li><a href="#music-loop-boundary-clicking">Music Loop Boundary Clicking</a></li>
  </ul>
</details>

## Silent MIDI Playback

### Symptoms
Sound effects (`.wav`, `.ogg`, `.mp3`) play properly, but background music (`.mid`) is completely silent.

### Cause
The MIDI synthesis engine failed to locate a valid General MIDI SoundFont bank (`.sf2`), or the specified SoundFont file path is invalid or unreadable.

### Solution
EasyWolf includes an embedded fallback SoundFont (**microGM**), but if running custom stripped builds or if you want high-fidelity instruments:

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
4. **Select in Settings Modal (<kbd>F2</kbd>):**
   Press <kbd>F2</kbd> (or <kbd>Start</kbd> on gamepad) while running the game, navigate to the **Audio** tab, choose **Custom File**, and browse to your `.sf2` soundbank. The selection is saved in `settings.ini` as `soundfont=file:<path>.sf2`.

---

## Browser Autoplay Audio Blocked

### Symptoms
In the Live Web Player, the game renders and runs at 60 UPS, but there is zero sound until you click or press a key.

### Cause
All modern web browsers (Chrome, Firefox, Safari, Edge) enforce an Autoplay Policy requiring a user gesture on the document before the WebAudio `AudioContext` is permitted to transition from `suspended` to `running`.

### Solution
Click anywhere on the game canvas or tap any key. EasyWolf's web runtime listens for touch, mouse, and keyboard events and automatically resumes the audio context.

---

## Audio Buffer Underruns and Crackling

### Symptoms
Audio crackles, stutters, or pops during intense map transitions or heavy CPU activity.

### Cause
The system audio callback drained the stream faster than the host synthesizer could supply sample blocks, resulting in an audio buffer underrun.

### Solution
1. **Inspect Audio Health via Telemetry HUD:**
   Press <kbd>F1</kbd> and use <kbd>Tab</kbd> to cycle to the **Audio** tab. Check the live counters:
   - `Buffer (ms)`: Current device buffer latency (typically 4–12 ms on desktop).
   - `Latency (ms)`: Total hardware presentation latency.
   - `Underruns`: Count of dropped audio buffer frames.
2. **Adjust Process Priority & Power Profiles:**
   On Linux and Windows laptops, ensure CPU frequency governors are set to `performance` rather than `powersave` to prevent cores from downclocking during short silence periods.
3. **Avoid Heavy Desktop Compositors:**
   If running windowed mode on Linux with software compositing, try running in fullscreen mode (<kbd>F11</kbd>).

---

## Music Loop Boundary Clicking

### Symptoms
An audible pop, click, or momentary silence gap occurs when background music loops back to the start.

### Cause
The audio track's metadata tags (`LOOPSTART`, `LOOPLENGTH`) specify sample indices that do not align with acoustic zero-crossings, creating a sharp DC offset discontinuity between the loop end and loop start.

### Solution
- EasyWolf's host audio engine automatically pre-decodes BGM tracks into memory (`Arc<[f32]>`) and applies micro-crossfades across sample boundaries to eliminate DC clicks.
- If authoring custom audio, ensure loop tags in Vorbis comments use sample counts rather than seconds:
  ```text
  LOOPSTART=176400
  LOOPLENGTH=3528000
  ```
