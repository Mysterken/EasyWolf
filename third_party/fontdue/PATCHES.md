# Patches to fontdue

Upstream: `fontdue` 0.9.5 from crates.io (<https://github.com/mooman219/fontdue>), the newest release
when this copy was made. Licences: `LICENSE-MIT`, `LICENSE-APACHE` and `LICENSE-ZLIB`, unchanged.

Used through `[patch.crates-io]` in the workspace `Cargo.toml`; the folder is excluded from the
workspace (`exclude = ["third_party/*"]`), so `cargo fmt`, clippy and the workspace lints skip it.
`ttf-parser` is patched the same way (`third_party/ttf-parser/PATCHES.md`); this copy resolves to it.

## The change

`src/font.rs`: glyphs are outlined when they are first used, not when the font loads.

Upstream's `Font::from_bytes` outlines every glyph the character map and the substitution tables name
and keeps all of the flattened outlines for the life of the font. One face of Android's Noto Sans CJK
(65535 glyphs) keeps 330 MiB that way, one face of Noto Serif CJK 482 MiB, `meiryo.ttc` 104 MiB; a
game uses a few hundred glyphs.

Now `Font` keeps a copy of the font file, a bit set of the glyph indices upstream would have outlined
(`outlined`), and one `OnceCell<Box<Glyph>>` per glyph. `Font::glyph` outlines a glyph with the same
code upstream ran at load (parse the face again, `outline_glyph` into a `Geometry`, `finalize`) the
first time `metrics_indexed`, `rasterize_indexed` or `rasterize_indexed_subpixel` ask for it, and an
index upstream would have skipped is an empty glyph, as before. `from_bytes` still fails on an index
outside the font, as before. One parsed face of Noto Sans CJK now costs its 32 MiB file copy and 10 MiB
for the 2000 glyphs used by the digest below; the raster of every glyph is byte for byte the same.

Consequences: `Font` is no longer `Sync` (a `OnceCell`; the engine is single threaded), and the
`parallel` feature has nothing to parallelise (it still builds). Everything else is unchanged.

The check is the `raster_digest` of `crates/wolf-host/examples/mem_report.rs --probe-font FILE`: an
FNV-1a digest of the pixels drawn for 8688 glyph renders (Latin, kana, a run of kanji, full-width
forms; sizes 12, 16, 24, 40), identical before and after the change for Noto Sans CJK
(`43a5ded7c8cec937`), Noto Serif CJK (`3f08036d4269e8f8`), Meiryo (`30ec63fa5f44c4fc`), Arial
(`8a8bf75c3d8a8e56`) and Roboto (`7a5ae1c4d8bfe423`). The tests of `crates/wolf-render` (the CFF2
regression `cff2_glyphs.rs`, `font_engine.rs`) draw through it.

Besides that, `Cargo.lock` loses the registry source of `fontdue`; `README.md`, the licences and `src/`
are the only other files here.

## Remove when

Upstream outlines glyphs lazily, or the engine stops depending on `fontdue`: delete this folder and the
`[patch.crates-io]` line, and run `cargo tree -d` (one `ttf-parser` 0.25 or newer).
