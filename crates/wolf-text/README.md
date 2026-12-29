# wolf-text

[![API](https://img.shields.io/badge/api-rustdoc-blue.svg)](https://mysterken.github.io/EasyWolf/api/wolf_text/)

> **The text of EasyWolf's menus, one table per language.**

The menus hold no words of their own: they read them from the Slint global `Tr`, which [`wolf-ui`](../wolf-ui/)'s build script writes from [`lang/en.toml`](lang/en.toml) with this crate. The developer HUD stays English and is not in the table, and neither is text the Rust code makes. Only English exists so far.

## Changing the menus' text

- A key is its section and its name: `add-game` under `[library]` is `Tr.library-add-game`.
- A word in braces, `{count}`, makes a function that takes it: `Tr.library-games-many(root.library-count)`.
- Names, key caps and units are written in the `.slint` file and listed in `NOT_TRANSLATED` in [`src/tests.rs`](src/tests.rs).

The tests (`just t wolf-text`) fail for a menu with text of its own, a key no menu uses, and a language whose keys or placeholders differ from English.

## Licensing

Licensed under MIT or Apache-2.0.
