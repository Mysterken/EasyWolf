# Audio Loop Tags & MIDI Synthesis

Detailed mechanics of background music looping, sample-accurate loop tags, SoundFont MIDI synthesis, and audio mixing.

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#audio-decoding-pipeline">Audio Decoding Pipeline</a></li>
    <li><a href="#seamless-sample-looping-and-metadata-tags">Seamless Sample Looping and Metadata Tags</a></li>
    <li><a href="#soundfont-midi-synthesis">SoundFont MIDI Synthesis</a></li>
    <li><a href="#blockring-streaming-architecture">BlockRing Streaming Architecture</a></li>
    <li><a href="#volume-normalization-and-gain-curve">Volume Normalization &amp; Gain Curve</a></li>
    <li><a href="#next-steps--related-documentation">Next Steps &amp; Related Documentation</a></li>
  </ul>
</details>

## Audio Decoding Pipeline

EasyWolf handles digital audio through platform-specialized pure-Rust pipelines:
- **Native Platforms (Desktop, Android AAudio):** Driven by `rodio::Decoder` (rodio 0.23) and `cpal` (0.18). Ogg Vorbis is decoded via `lewton`, linear PCM WAV via `hound`, and MP3 via `symphonia` (`symphonia-mp3`, the 0.5 line rodio requires): the crates name rodio's `lewton` and `hound` features, since its default `vorbis` and `wav` features would switch to Symphonia's decoders.
- **Web Platform (WASM):** Direct streaming via `symphonia` 0.6 (with native `mp3`, `ogg`, `vorbis`, `wav`, and `pcm` features enabled; gapless, so a Vorbis stream ends at its last granule position and MP3 encoder delay and padding are trimmed), decoding audio streams directly from virtual archive slices into WebAudio `AudioBuffer` and `AudioContext` nodes.
- **MIDI Synthesizer:** Standard MIDI Files (`.mid`) are synthesized in real-time through SoundFont (`.sf2`) banks via [`rustysynth`](https://crates.io/crates/rustysynth).

## Seamless Sample Looping and Metadata Tags

WOLF RPG Editor titles specify loop points in track metadata:
- **Ogg Vorbis Comments:** `LOOPSTART=` and `LOOPLENGTH=` (or `LOOP_START=` / `LOOP_LENGTH=`), measured in **PCM sample frames**. Matching WOLF RPG Editor manual constraints, the engine inspects the first 1024 bytes of the stream (`OGG_TAG_WINDOW = 1024`).
- **MP3 ID3v2 Tags:** The parser scans the entire raw ID3v2 container text (stripping NUL bytes to handle UTF-16 strings as ASCII) for `loopstart=` and `looplength=`, measured in **milliseconds**.

### Loop Point Mechanics

```mermaid
flowchart LR
    Start["0: Track Start"] --> PreLoop["Intro / Pre-Loop Segment"]
    PreLoop --> LoopStart["Loop Start (LOOPSTART)"]
    LoopStart --> Body["Loop Body"]
    Body --> LoopEnd["Loop End (LOOPSTART + LOOPLENGTH)"]
    LoopEnd -.->|"Sample-accurate Rewind"| LoopStart
```

1. **Initial Playback:** Playback starts at frame 0 (the track introduction), plays continuously across the loop start point, and proceeds through the loop body to `loop_end`.
2. **Loop Boundary:** The loop end position is `LOOPSTART + LOOPLENGTH`. If `LOOPLENGTH` is omitted, the loop end defaults to the physical end of the file (`total_frames`).
3. **Sample-Accurate Rewind:** When playback reaches `loop_end`, the decoder rewinds the sample buffer index directly to `LOOPSTART`. This eliminates click artifacts and latency gaps without altering audio pitch or duration.

## SoundFont MIDI Synthesis

MIDI tracks are rendered in real time through SoundFonts (`.sf2`):
- **SoundFont Resolution Order:**
  1. **Environment Variable:** `EASYWOLF_SOUNDFONT` (development override or custom user bank).
  2. **Game Root Directory:** The first `.sf2` file located in the game folder (the parent directory of `Data/`).
  3. **Data Directory:** Any `.sf2` file located directly in `Data/`.
  4. **System SoundFonts:** On Linux/Unix platforms, standard soundbanks (`/usr/share/sounds/sf2/FluidR3_GM.sf2`, `/usr/share/sounds/sf2/default-GM.sf2`, `/usr/share/soundfonts/default.sf2`).
  5. **Embedded Fallback:** Built-in compact General MIDI soundbank (`microGM`, ~2.6 MB).
  *(On Android, the engine prioritizes the player's folder selection in Settings before checking `EASYWOLF_SOUNDFONT` and APK assets).*
- **Synthesizer Engine:** Uses `rustysynth` in stereo at the rate the output mixes at: the device's native rate of the low-latency stream (48 kHz on most phones and many PCs, from the `AAudio` stream on Android and the `cpal` default config on desktop), so neither the mixer nor the system (Android's AudioFlinger) resamples the music. Where the rate is not known (`rodio`'s default stream, the browser) it renders at 44.1 kHz (`MIDI_SAMPLE_RATE`).
- **On-Demand Lazy Loading:** The SoundFont loader (`SoundFontLoader`) is completely untouched and consumes zero heap or synthesis memory at startup. Reading, parsing, and synthesizer voice allocation occur on-demand only when the first playable `.mid` / `.midi` track is requested. Titles using exclusively digital audio (WAV/OGG/MP3) incur zero SoundFont memory overhead.
- **RPG Maker / WOLF Loop Markers:** MIDI sequences carrying loop controller markers (CC 111 / RPG Maker loop type) restart seamlessly from the marker when reaching the sequence end, without reallocating synthesizer voice state.

## BlockRing Streaming Architecture

Audio rendering executes asynchronously from the main game simulation thread:
- **Bounded Channels:** Implemented via standard library bounded channels (`std::sync::mpsc::sync_channel`), maintaining `BLOCK_FRAMES = 512` stereo frames per block ($\approx 11.6\text{ ms}$ at 44.1 kHz).
- **Buffer Ahead:** The background synthesizer thread maintains `RING_BLOCKS = 3` blocks ahead of the audio callback (~35 ms buffer ahead), isolating playback from 60 Hz simulation drops or disk I/O pauses.
- **Starvation Handling:** Under severe CPU throttling or starvation (`Starved::Silence`), the audio callback outputs 128 frames of silence (`SILENCE_SAMPLES`) per underrun rather than blocking the audio driver thread.
- **Memory Cache Limits:** Encoded music streams and decoded PCM sound effects are governed by dedicated LRU cache limits:
  - `BGM_CACHE_LIMIT = 4`: Up to 4 active music streams kept in memory.
  - `SOUND_CACHE_LIMIT = 64`: Up to 64 decoded PCM sound effects kept in memory for instantaneous zero-latency replay.

## Volume Normalization and Gain Curve

### Volume 0% Normalization Invariant

In standard WOLF RPG Editor behavior, projects often leave background music volume integers initialized to 0 in authoring dialogs:
- **Command 140 (BGM Playback):** Evaluates `Game.dat` settings byte 39 (`zero_volume_is_full = 39`). For legacy projects (v2.0x–v2.30) or projects where byte 39 is enabled, a volume parameter of `0%` is treated as unconfigured and automatically defaults to `100%` full volume. If a modern project explicitly clears byte 39, volume 0% remains silent (gain 0.0).
- **System Variable 95 (`SYSTEM_BGM_VOLUME`):** When recorded into system variables (`record_bgm_levels`), volume 0 is unconditionally reflected as 100 via `bgm_volume_percent`.
- **System Variables 100–102 (`SYSTEM_MASTER_VOLUMES`):** Master BGM (`100`), BGS (`101`), and SE (`102`) volume multipliers (default `100%`) scale active and newly started playback via `VolumeHandle` and synchronize bidirectionally with the <kbd>F2</kbd> Settings modal.
- **Database Sound Lists (SysDB 1):** Sound entries in system database lists unconditionally default volumes $\le 0$ to 100.

### DxLib Non-Linear Volume Curve

To match original DxLib and `Game.exe` acoustics, EasyWolf applies a square-root non-linear gain curve to playback volumes:

$$gain = \sqrt{\frac{\text{volume}}{100}}$$

This expansion ensures that quiet sound effects (such as footsteps or ambient wind configured at volume 1%–5%) remain perceptible and audible rather than inaudible under linear attenuation.

---

## Synthetic Voice

Event command 122's `<<MS_VOICE_PLAY` speaks a string with the platform's text-to-speech. `wolf-core` parses the command into a `SpeechRequest`, and the host gives it to the installed `SpeechEngine` (`EngineHost::set_speech_engine`). There is one voice at a time: a new request stops the one being spoken, and the event does not wait for it. When the platform cannot speak, the string variable keeps its text.

**Volume:** Without `/ABS`, the `VOL` option (100 when missing) is multiplied by the SE master volume (system variable 102, in percent). In the desktop and Android players, the **SE** slider sets that variable, and the **Master** slider multiplies the result. With `/ABS`, neither applies. No backend plays louder than 100.

**Rate and voice:** SAPI's rate of -10 to 10 becomes a multiplier of the normal speed, `3^(rate / 10)`. A requested voice name is looked for among the platform's voices, ignoring case. When none matches, a name containing "Japanese" or "Haruka" selects a Japanese voice, and one containing "English" or "Zira" selects an English voice.

| Platform | Backend | Differences |
| :--- | :--- | :--- |
| Windows | WinRT speech synthesizer (`tts` crate) | These are not the SAPI desktop voices, so a name such as "Microsoft Haruka Desktop - Japanese" falls back to the language. The slowest rate is half speed. |
| macOS | The `say` command | `[` in the game's text is replaced by `(`, so that the text cannot embed `say` commands. |
| Linux | Speech Dispatcher's `spd-say` | Needs `spd-say` and its daemon at run time (the `speech-dispatcher` package), and nothing at build time. Stopping a voice also drops what other Speech Dispatcher clients have queued. |
| Android | `android.speech.tts.TextToSpeech` | Only the voice's language (Japanese or English) is used; otherwise the device's language. Speech stops when the app goes to the background. |
| Web | Web Speech API | The browser supplies the voices. The **Master** slider does not apply to them. |

---

## Next Steps &amp; Related Documentation

- **Host Audio Pipeline:** See how Symphonia decoders, PCM buffers, and thread-safe channels are wired in [wolf-host Architecture](internals_host.md).
- **SoundFont Customization:** Learn how to configure custom soundbanks in [Custom MIDI SoundFonts (.sf2)](../guides/patches_soundfonts.md).
- **Audio Troubleshooting:** Resolve crackling, loop clicks, or missing instruments in [Audio &amp; Sound Quirks](../guides/troubleshooting_audio.md).
- **Subsystem Map:** Return to the [Engine Execution Semantics](../engine_semantics.md) overview.
