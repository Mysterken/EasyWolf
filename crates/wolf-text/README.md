# wolf-text

[![API](https://img.shields.io/badge/api-rustdoc-blue.svg)](https://mysterken.github.io/EasyWolf/api/wolf_text/)

> **The text of EasyWolf's menus and messages, one table per language.**

EasyWolf's menus and messages hold no words of their own. They come from [`lang/en.toml`](lang/en.toml): the `.slint` menus read them from the global `Tr`, which [`wolf-ui`](../wolf-ui/)'s build script writes, and the Rust code calls the functions of `wolf_text::tr`, which this crate's build script writes. English and Japanese ([`lang/ja.toml`](lang/ja.toml), whose head holds the glossary) exist. Which one is read is the program-wide language set with `set_system_language` and `set_chosen_language`. [Correcting a translation](../../docs/public/guides/translating.md) is written up for people who do not program.

Log lines, crash reports, the command line's help and output, the developer HUD and the technical cause inside an error stay English and are not in the table.

## Changing the text

- A key is its section and its name: `add-game` under `[library]` is `Tr.library-add-game` in Slint and `tr::library_add_game()` in Rust.
- A word in braces makes a function that takes it: `tr::messages_not_removed(title, error)`.
- Two keys that differ in `-one` and `-many` are one counted text: `tr::messages_files(count)`.
- The web page holds its words itself, so it shows before anything loads: `[web]` entries are copied into the `TEXT` block of [`index.html`](../wolf-web/index.html), and `data-text` marks say which element holds which entry. A test fails when the two differ and prints the block to paste.
- Each entry is a whole sentence. Do not join a sentence from pieces: another language orders its words differently.
- Names, key caps and units are written where they are shown and listed in `NOT_TRANSLATED` in [`src/tests.rs`](src/tests.rs).

The tests (`just t wolf-text`) fail for a menu with text of its own, a key nothing uses, and a language whose keys or placeholders differ from English. They do not find text of its own in Rust code, so look for it in review.

## Licensing

Licensed under MIT or Apache-2.0.
