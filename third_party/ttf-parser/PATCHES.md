# Patches to ttf-parser

Upstream: `ttf-parser` 0.25.1 from crates.io (<https://github.com/harfbuzz/ttf-parser>), the newest
release when this copy was made. Licences: `LICENSE-MIT` and `LICENSE-APACHE`, unchanged.

Used through `[patch.crates-io]` in the workspace `Cargo.toml`; the folder is excluded from the
workspace (`exclude = ["third_party/*"]`), so `cargo fmt`, clippy and the workspace lints skip it.

## The change

`src/tables/cff/cff2.rs`, `parse_char_string`: `parser.builder.close();` after
`_parse_char_string(...)`. CFF1 closes the last contour at `endchar`; CFF2 has no `endchar`, so the
last contour was never closed. `fontdue` draws a contour's closing edge only on a `close` event, and
fills the whole box of a last contour that does not end on its start point (the L of Noto Sans CJK JP).

Besides that line, `Cargo.toml` gained `[lints.rust] mismatched_lifetime_syntaxes = "allow"` (upstream's
lint, silenced so builds stay free of warnings) and lost its `[[example]]`, `[[test]]` and `[dev-dependencies]`
sections (the folders are not copied), and `tests/`, `examples/` and `testing-tools/` are not here.

The regression test is `crates/wolf-render/src/cff2_glyphs.rs`.

## Remove when upstream releases the fix

When crates.io has a `ttf-parser` that closes CFF2 contours, delete this folder, the
`[patch.crates-io]` section and the `exclude` line, bump `ttf-parser` in `crates/wolf-render`, and
run `cargo tree -d` (fontdue and wolf-render must resolve one `ttf-parser` 0.25 or newer).
