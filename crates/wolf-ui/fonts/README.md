# The menu font

`EasyWolf UI` is [Selawik](https://github.com/microsoft/Selawik) by Microsoft, release 1.01, under
the SIL Open Font License 1.1 (`OFL.txt`). "Selawik" is a reserved font name, so the files carry
another one; they add one glyph, the password dot.

| File | Made from | Used for |
| --- | --- | --- |
| `EasyWolfUI-Regular.ttf` | `selawk.ttf` | the menus, and Segoe UI's stand-in in games |
| `EasyWolfUI-Semibold.ttf` | `selawksb.ttf` | headings |

Both come from the same download, `Selawik_Release.zip` of release 1.01. To make them again, with
fontTools installed:

```bash
python3 tools/make_ui_font.py selawk.ttf crates/wolf-ui/fonts/EasyWolfUI-Regular.ttf
python3 tools/make_ui_font.py selawksb.ttf crates/wolf-ui/fonts/EasyWolfUI-Semibold.ttf
```

The menus are drawn with `EasyWolfUI-Japanese-Regular.ttf` and `-Semibold.ttf`, the same faces
with Japanese added from [Noto Sans JP](https://github.com/google/fonts/tree/main/ofl/notosansjp)
by the Noto project, under the SIL Open Font License 1.1 (`OFL-NotoSansJP.txt`). To keep the
programs small they hold only the characters the menus' text uses. A translation that brings in a
new one fails the build of `wolf-ui`, which names it; make the faces again with the command below.
Noto draws many characters as strokes that overlap. The tool merges them, which needs skia-pathops
beside fontTools: a build embeds each glyph as its distance to the nearest edge, so an overlap left
in shows as a grey blot, and `wolf-ui`'s build refuses such a face.

Made from `NotoSansJP[wght].ttf` (SHA-256
`c2f3b4d463500a2ddcd3849cded1fceeb9fd6d1c32e6cbecd568453ba50fc68f`):

```bash
python3 tools/make_ui_font.py --japanese "NotoSansJP[wght].ttf"
```

The build embeds only the letters the menus use, and fails if a letter would come from a font of the
machine that builds.
