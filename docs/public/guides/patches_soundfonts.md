# Custom MIDI SoundFonts (.sf2)

Configure SoundFont 2 (`.sf2`) instrument banks for WOLF RPG games that use MIDI (`.mid`) music.

<div class="interactive-audio-widget" id="audio-demo-widget">
  <div style="font-weight: 700; font-size: 15px; margin-bottom: 6px;">Interactive Audio Comparison</div>
  <div style="font-size: 13px; opacity: 0.85; margin-bottom: 12px;">Compare a raw square-wave synth tone with a multi-voice SoundFont-style chord directly in your browser:</div>
  <div class="audio-demo-row">
    <div class="audio-demo-card">
      <div class="audio-demo-title">Basic 8-bit Synthesizer</div>
      <div class="audio-demo-desc">Raw square wave tone without layered samples or acoustic decay.</div>
      <button type="button" class="audio-play-btn" id="play-retro-synth">Play 8-bit Synth</button>
    </div>
    <div class="audio-demo-card">
      <div class="audio-demo-title">SoundFont 2 Style</div>
      <div class="audio-demo-desc">Multi-voice harmonic modeling with softer decay and resonance.</div>
      <button type="button" class="audio-play-btn" id="play-sf2-synth" style="background: rgba(72, 187, 120, 0.15); border-color: rgba(72, 187, 120, 0.4); color: #48bb78;">Play SoundFont Tone</button>
    </div>
  </div>
  <div style="margin-top: 12px; text-align: right;">
    <button type="button" id="stop-synth" style="padding: 5px 12px; font-size: 12px; border-radius: 4px; border: 1px solid rgba(255,255,255,0.2); background: transparent; color: var(--fg); cursor: pointer;">Stop Audio</button>
  </div>
</div>

## The Embedded SoundFont Synthesizer

Many classic WOLF RPG games use Standard MIDI (`.mid`) files written for the Windows *Microsoft GS Wavetable Synth*. Because Linux, macOS, Android, and browsers do not include that Windows synth, EasyWolf embeds a pure-Rust SoundFont 2 synthesizer (`rustysynth`) with the **microGM** General MIDI bank:

- Zero external C/C++ audio dependencies, producing identical MIDI playback across every platform.

- Lazy loading: SoundFonts parse into RAM only when a game plays a MIDI track, using zero memory for games with OGG/WAV/MP3 music.

## Custom SoundFont Setup

Replace the built-in bank with any General MIDI `.sf2` file (such as Roland SC-55, SGM-V2.01, or FluidR3):

### 1. In Android Settings (`Back` / Three-Finger Swipe Down)

On Android, open **Settings → Audio**, select **Custom File** under **SoundFont**, and pick your `.sf2` bank. The setting saves in `settings.ini` as `soundfont=file:<name>.sf2` (the filename inside EasyWolf's SoundFonts store).

### 2. Via Environment Variable (Desktop)

```bash
export EASYWOLF_SOUNDFONT="/path/to/FluidR3_GM.sf2"
wolf-desktop path/to/Game/
```

### 3. Inside a Game Folder (Desktop & Android)

Place `soundfont.sf2` (or any `.sf2` file) directly in the game folder beside `Game.exe` or inside `Data/`. On Android, you can also bundle `Data/soundfont.sf2` inside a patch `.zip` (with the `Data/` wrapper) and enable it from the game card's **Patches** sheet.

### 4. Bundling into a Standalone APK (Source Checkout)

```bash
python3 tools/package_apk.py --data path/to/Data --soundfont path/to/my_soundbank.sf2
```

## Polyphony and Loop Tags

- Supports up to 64 simultaneous voices with reverb, chorus, and low-pass filter processing.

- Honors MIDI loop markers and Vorbis `LOOPSTART` / `LOOPLENGTH` tags for sample-accurate background music looping.

> [!NOTE]
> For the lock-free `BlockRing` MIDI synthesis thread and audio cache internals, see [wolf-host Architecture](../explanation/internals_host.md#audio-synthesis-and-sample-tag-looping).
