# wolf-host-ui

> **The Slint screens of `wolf-ui` bridged onto the `wolf-host` overlay layer.**

`wolf-host-ui` holds the in-game settings modal, the developer HUD and the game launcher. Their
layouts are declared in `.slint` files (the [`wolf-ui`](../wolf-ui/) crate) and rendered by Slint's
software renderer into the pixels of an `OverlayCanvas`; Slint owns no window, event loop or GPU
context. Splitting them out of [`wolf-host`](../wolf-host/) keeps the game runner and the headless
tools (`wolf-tools`) free of any UI toolkit. The front ends (`wolf-desktop`, `wolf-web`,
`wolf-android`) depend on both crates.

---

## Modules

| Module | Responsibility | Key Types |
| :--- | :--- | :--- |
| [`settings_overlay`](src/settings_overlay/mod.rs) | The tabbed settings modal: rows, layout, keyboard / pointer / gamepad input | `SettingsOverlay`, `SettingsOverlayState`, `SettingsTab`, `SettingsNav` (from `wolf-host`) |
| [`settings_session`](src/settings_session.rs) | The modal's edits applied to a running `EngineHost` (volumes, HUD, storage requests) | `SettingsSession`, `SettingsContext`, `HudClip`, `StorageRequest` |
| [`slint_overlay`](src/slint_overlay.rs) | The Slint settings modal drawn into the overlay (once its card is in place, only the card's rectangle is updated; the component is kept between openings) | `SlintOverlay`, `SlintEvent`, `ModalSpot`, `SettingsPresentation`, `About`, `Storage` |
| [`slint_hud`](src/slint_hud.rs) | The developer HUD | `HudCopy` |
| [`slint_editor`](src/slint_editor.rs) | Live paused-frame Touch Layout Editor rendered into the overlay | `SlintTouchEditor`, `EditorEvent`, `EditorChrome` |
| [`quick_bar`](src/quick_bar.rs) | The quick bar that hangs from the top edge, configured via `easywolf.toml` | `QuickBar`, `QuickButton`, `QuickBarPolicy` |
| [`settings_session::play_panel`](src/settings_session/play_panel.rs), [`slint_panel`](src/slint_panel.rs) | The "Save anywhere" and "Message history" panels | `PlayPanelKind`, `MomentFilesDebug` |
| [`slint_launcher`](src/slint_launcher/mod.rs) | The game library, its sheets and dialogs | `SlintLauncher`, `LauncherUiEvent`, `LauncherSpot`, `PackageForm`, `PackageState`, `DetailsForm` / `IconEdit` (from `wolf_host::library`, native targets) |

---

## Testing

```bash
just t wolf-host-ui
```
