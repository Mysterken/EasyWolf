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

The build embeds only the letters the menus use, and fails if a letter would come from a font of the
machine that builds.
