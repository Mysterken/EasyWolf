# Credits

EasyWolf stands on the work of other people. This page thanks them.

## The original creators

**WOLF RPG Editor** is made by **SmokingWOLF** and **SilverSecond**. Every game EasyWolf plays
exists because of their editor, and the formats and behavior EasyWolf reproduces are theirs.
EasyWolf is an independent project and is not affiliated with, endorsed by or sponsored by them.
*WOLF RPG Editor* is their software and trademark (see [LEGAL.md](LEGAL.md)).

## Open-source software

EasyWolf is written in Rust and is built on these libraries. Each one is distributed under its own
license; see its project page for the terms.

| Area | Libraries |
| --- | --- |
| Launcher and settings interface | [Slint](https://slint.dev) |
| Graphics and windowing | [wgpu](https://wgpu.rs), [winit](https://github.com/rust-windowing/winit), [softbuffer](https://github.com/rust-windowing/softbuffer) |
| Audio | [rodio](https://github.com/RustAudio/rodio), [cpal](https://github.com/RustAudio/cpal), [symphonia](https://github.com/pdeljanov/Symphonia), [rustysynth](https://github.com/sinshu/rustysynth) |
| File formats and text | [binrw](https://binrw.rs), [encoding_rs](https://github.com/hsivonen/encoding_rs), [lz4_flex](https://github.com/PSeitz/lz4_flex), [miniz_oxide](https://github.com/Frommi/miniz_oxide) |
| Fonts | [skrifa and read-fonts](https://github.com/googlefonts/fontations) (Fontations), [zeno](https://github.com/dfrg/zeno), [fontdb](https://github.com/RazrFalcon/fontdb) |
| Clipboard | [arboard](https://github.com/1Password/arboard) |
| Memory and byte handling | [bytemuck](https://github.com/Lokathor/bytemuck) |
| Android | [ndk](https://github.com/rust-mobile/ndk) |
| Tests | [pretty_assertions](https://github.com/rust-pretty-assertions/rust-pretty-assertions) |

The complete list, with exact versions, is in `Cargo.lock`.

### Reference material

The binary formats are described in the community's open schemas. These projects were read for
their structure and are not dependencies; EasyWolf's parsers are its own:

- [Kaitai Struct](https://kaitai.io) descriptions of the editor's file formats.
- Community converters and translation tools for the formats, whose notes on text encoding and
  string padding helped.

### Bundled assets

- The menus are drawn with [Selawik](https://github.com/microsoft/Selawik) by Microsoft (SIL Open
  Font License 1.1), its Regular and, for headings, its Semibold, each with one glyph added under
  another name: see
  [`crates/wolf-ui/fonts/`](crates/wolf-ui/fonts/README.md).
- The menus' Japanese letters are from [Noto Sans JP](https://github.com/google/fonts/tree/main/ofl/notosansjp)
  by the Noto project (SIL Open Font License 1.1), put into the same faces.
- **Misaki Gothic**, the built-in 8 x 8 bitmap font, is by Num Kadoma
  ([Little Limit](https://littlelimit.net/misaki.htm)): free to use, copy, modify and distribute,
  without warranty.
- **microGM**, the SoundFont that plays the MIDI music of games that bring none, is by Bruno
  Lopez and is licensed under the WTFPL 2.0. Its attribution is in
  [`crates/wolf-web/assets/README.md`](crates/wolf-web/assets/README.md).

## The community

- The **Woditor** wiki contributors, who documented how the editor and its
  games behave long before this project existed.
- The **translation community**, whose tools and notes on the formats are a standing reference.
- The **beta testers**, who played games on real devices and reported what did not match the
  original.

## License

EasyWolf is an independent, clean-room implementation of the WOLF RPG Editor player. It is
distributed under the terms of both the **MIT License** and the **Apache License (Version 2.0)**,
at your option: see [LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE).
