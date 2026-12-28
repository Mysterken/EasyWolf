# wolf-native

What the desktop and Android front ends of EasyWolf share. The browser front end plays through Web Audio and does not use this crate.

## `sound`

One sound player for both apps: sound effects, looping music and background sounds (Ogg, MP3, WAV, or MIDI through a SoundFont) and the sound of video pictures, mixed with `rodio`.

| Type | Role |
| :--- | :--- |
| `SoundPlayer` | A game's sound library and the output it plays on. Calls made while a device is still opening are kept and played once it is open. |
| `SoundOutput` | What a front end's output stream does: start a player, start a sound effect, name its rate. |
| `GameSounds` | Where a game's sound files come from. |
| `Voices` | What is playing now, so that a front end can pause or stop it from outside. |
| `forward_audio_engine!` | Makes a front end's engine type an `AudioEngine` over the player. |

Each app keeps its output stream, its files, its SoundFont search and the stream of its menu sounds.
