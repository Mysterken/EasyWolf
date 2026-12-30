# wolf-ui

[![Docs](https://img.shields.io/badge/docs-internals--host-informational.svg)](https://mysterken.github.io/EasyWolf/explanation/internals_host.html)
[![API](https://img.shields.io/badge/api-rustdoc-blue.svg)](https://mysterken.github.io/EasyWolf/api/wolf_ui/)
[![Slint](https://img.shields.io/badge/ui-Slint-2379F4.svg)](https://slint.dev)

> **Pre-compiled [Slint](https://slint.dev) UI components for EasyWolf's launcher shelf, settings modal, and developer HUD.**

`wolf-ui` compiles [`ui/main.slint`](ui/main.slint) and its imported `.slint` sheets in [`build.rs`](build.rs) with the Material style and embedded resources for the software renderer. The words the components show are not in the `.slint` files: they read the global `Tr`, which the build script writes from [`wolf-text`](../wolf-text/)'s table. The crate holds no runtime game logic and depends on no engine crate; [`wolf-host-ui`](../wolf-host-ui/) consumes the generated structs via [`slint_ui.rs`](../wolf-host-ui/src/slint_ui.rs).

---

## Why a Dedicated Crate?

Compiling `ui/main.slint` produces roughly **11 MB** of generated Rust code (~2–3 GB peak `rustc` memory). When that lived inside `wolf-host`, every edit to `wolf-core`, `wolf-render`, or `wolf-host` recompiled all generated UI code. Isolating it in `wolf-ui` ensures the `.slint` codegen only rebuilds when a file under [`ui/`](ui/) changes.

## Exported Slint Surface

| Export | Source | Role |
| :--- | :--- | :--- |
| `LauncherWindow` | [`ui/launcher/window.slint`](ui/launcher/window.slint) | Console-style game library shelf, sorting/search, and import controls |
| `SettingsModal` | [`ui/settings/modal.slint`](ui/settings/modal.slint) | In-game & launcher settings (display, audio, controls, touch pad, system) |
| `DeveloperHud` | [`ui/hud/diagnostic.slint`](ui/hud/diagnostic.slint) | Interactive developer HUD overlay tabs, cells, and rows (`HudCellData`, `HudRowData`) |
| `TouchEditor` | [`ui/editor/touch_editor.slint`](ui/editor/touch_editor.slint) | Live paused-frame Touch Layout Editor toolbar, preset picker, and button inspector |
| `Pal`, `Spot`, `Env`, `GameItem`, `PatchItem`, `SaveCopy` | [`ui/palette.slint`](ui/palette.slint) | Theme palette globals and typed list/card data models |

---

## Testing & Verification

```bash
# Type-check and compile generated Slint UI modules
cargo check -p wolf-ui

# Verify generated rustdoc builds cleanly
RUSTDOCFLAGS="-D warnings" cargo doc -p wolf-ui --no-deps
```
