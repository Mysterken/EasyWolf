# SoundFont Asset Attribution

## `soundfont.sf2` (microGM)

- **Name:** microGM (`microgm-opt-tn`)
- **Author:** Bruno Lopez (lfzawacki / lfz)
- **Origin:** [Musical Artifacts #2529](https://musical-artifacts.com/artifacts/2529)
- **Format:** SoundFont 2 (`.sf2`), 137 presets (128 General MIDI melodic instruments + 9 drum kits)
- **License:** WTFPL 2.0 (Do What The Fuck You Want To Public License, Version 2)

```text
        DO WHAT THE FUCK YOU WANT TO PUBLIC LICENSE
                    Version 2, December 2004

 Copyright (C) 2004 Sam Hocevar <sam@hocevar.net>

 Everyone is permitted to copy and distribute verbatim or modified
 copies of this license document, and changing it is allowed as long
 as the name is changed.

            DO WHAT THE FUCK YOU WANT TO PUBLIC LICENSE
   TERMS AND CONDITIONS FOR COPYING, DISTRIBUTION AND MODIFICATION

  0. You just DO WHAT THE FUCK YOU WANT TO.
```

### Usage in EASYWolf
This SoundFont serves as the fallback synthesizer soundbank for the browser/WASM client (`wolf-web`). It is loaded only when playing a game containing MIDI BGM tracks (`*.mid`) where neither the game archive nor the user provides a dedicated SoundFont.
