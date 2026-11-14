# Custom MIDI SoundFonts (.sf2)

Learn how to configure SoundFont 2 banks for MIDI background music and sound effects.

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#the-embedded-soundfont-synthesizer">The Embedded SoundFont Synthesizer</a></li>
    <li><a href="#custom-soundfont-setup">Custom SoundFont Setup</a></li>
    <li><a href="#voice-allocation-and-polyphony">Voice Allocation and Polyphony</a></li>
    <li><a href="#audio-loop-points-and-tags">Audio Loop Points and Tags</a></li>
  </ul>
</details>

<div class="interactive-audio-widget" id="audio-demo-widget">
  <div style="font-weight: 700; font-size: 15px; margin-bottom: 6px;">🎧 Live Interactive Audio Comparison</div>
  <div style="font-size: 13px; opacity: 0.85; margin-bottom: 12px;">Listen to how a custom SoundFont enhances synthesizer harmonics directly in your browser:</div>
  <div class="audio-demo-row">
    <div class="audio-demo-card">
      <div class="audio-demo-title">👾 Basic 8-bit Synthesizer</div>
      <div class="audio-demo-desc">Raw square wave retro tone without multi-sample instrument layers or natural decay.</div>
      <button type="button" class="audio-play-btn" id="play-retro-synth">▶️ Play 8-bit Synth</button>
    </div>
    <div class="audio-demo-card">
      <div class="audio-demo-title">🎹 SoundFont 2 Simulation</div>
      <div class="audio-demo-desc">Harmonic multi-voice instrument modeling with soft low-pass filters and natural acoustic resonance.</div>
      <button type="button" class="audio-play-btn" id="play-sf2-synth" style="background: rgba(72, 187, 120, 0.15); border-color: rgba(72, 187, 120, 0.4); color: #48bb78;">▶️ Play SoundFont Tone</button>
    </div>
  </div>
  <div style="margin-top: 12px; text-align: right;">
    <button type="button" id="stop-synth" style="padding: 5px 12px; font-size: 12px; border-radius: 4px; border: 1px solid rgba(255,255,255,0.2); background: transparent; color: var(--fg); cursor: pointer;">⏹️ Stop Audio</button>
  </div>
</div>

## The Embedded SoundFont Synthesizer

Classic WOLF RPG games use Standard MIDI (`.mid`) files that rely on the Windows Microsoft GS Wavetable Synth. Because Linux, Android, and macOS lack this proprietary synth, EasyWolf embeds a pure-Rust SoundFont 2 synthesizer (`rustysynth`).
- Zero external C/C++ audio dependencies.
- Identical, bit-accurate MIDI rendering across all operating systems.
- On-demand lazy loading: SoundFonts are parsed and loaded into RAM only upon the first playable MIDI track, consuming zero memory when playing games with digital audio (WAV/OGG).

## Custom SoundFont Setup

You can replace the default General MIDI soundbank with any high-quality `.sf2` file (such as Roland SC-55 soundfont, SGM-V2.01, or FluidR3):

### 1. In the Launcher GUI & In-Game Settings (<kbd>F2</kbd>)
Press <kbd>F2</kbd> (or open the Settings Drawer on Android) and navigate to the **Audio** tab. Under **SoundFont**, select **Custom File** and pick your `.sf2` bank. The setting is saved in `settings.ini` as `soundfont=file:<path>.sf2`.

### 2. Via Environment Variable
Set `EASYWOLF_SOUNDFONT` before launching the game:
```bash
export EASYWOLF_SOUNDFONT="/path/to/FluidR3_GM.sf2"
wolf-desktop path/to/Game/
```

### 3. File in Game Directory or Mod Overlay
Place a SoundFont file named `soundfont.sf2` (or any `.sf2` file) directly in the game folder beside `Game.exe` or inside `Data/`.

> [!TIP]
> **Mod Overlay Bundling:** Audio modders can bundle a custom `soundfont.sf2` directly inside a mod overlay `.zip` archive or patch directory (e.g. `MyMusicMod.zip/soundfont.sf2` or `MyMusicMod/Data/soundfont.sf2`). EasyWolf's layered VFS automatically mounts and discovers SoundFonts packaged within active mod overlays.

### 4. When Packaging Standalone Releases
When bundling an APK or containerized package, supply the soundfont flag:
```bash
python3 tools/package_apk.py --data path/to/Data --soundfont path/to/my_soundbank.sf2
```

## Voice Allocation and Polyphony

- Supports up to 64 simultaneous voices with intelligent voice stealing on low-end hardware.
- Real-time reverb, chorus, and low-pass filter processing.

## Audio Loop Points and Tags

EasyWolf honors custom loop points in MIDI and Vorbis comments (`LOOPSTART`, `LOOPLENGTH`), ensuring seamless music transitions without audible hiccups.

> [!NOTE]
> For the internal design of the lock-free `BlockRing` MIDI synthesis thread and audio cache, see the [wolf-host Architecture Deep Dive](../explanation/internals_host.md#audio-synthesis-and-sample-tag-looping).
