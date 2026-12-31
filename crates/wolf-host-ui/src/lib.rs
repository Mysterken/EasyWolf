//! `EasyWolf` host UI: the Slint screens of `wolf-ui` bridged onto the `wolf-host` overlay layer.
//!
//! The settings modal, the developer HUD and the game launcher are declared in `.slint` files
//! (the `wolf-ui` crate) and rendered by Slint's software renderer into
//! [`wolf_render::overlay::OverlayCanvas`] pixels; Slint owns no window, event loop or GPU
//! context. Keeping them here leaves `wolf-host` (and the headless `wolf-tools`) free of any UI
//! toolkit; the front ends (`wolf-desktop`, `wolf-web`, `wolf-android`) use both crates.
//!
//! # Modules
//!
//! - [`settings_overlay`]: the in-game settings modal and its keyboard, pointer and gamepad input.
//! - [`quick_bar`]: the quick bar island (Settings, Fast-Forward, held Ctrl, Sub and the
//!   game's extra keys), drawn without Slint.
//! - [`settings_session`]: the modal's edits applied to a running [`wolf_host::EngineHost`].
//! - [`slint_overlay`]: the Slint settings modal drawn into the overlay.
//! - [`slint_editor`]: the chrome of the live touch layout editor.
//! - [`slint_hud`]: the developer HUD.
//! - [`slint_launcher`]: the game library and its sheets.

#![cfg_attr(not(test), deny(missing_docs))]
// Complexity gates (thresholds in the root clippy.toml). A flat table that
// cannot be split takes `#[allow(clippy::lint, reason = "...")]` on the function itself.
#![cfg_attr(
    not(test),
    deny(
        clippy::cognitive_complexity,
        clippy::too_many_lines,
        clippy::excessive_nesting,
        clippy::large_types_passed_by_value,
        clippy::large_stack_arrays
    )
)]
// Test code is outside the complexity gates, as it is outside the strict lints: the loops of a
// test over its cases read better nested than split into helpers.
#![cfg_attr(
    test,
    allow(
        clippy::excessive_nesting,
        reason = "test code is outside the complexity gates"
    )
)]

mod accent;
pub mod quick_bar;
pub mod settings_overlay;
pub mod settings_session;
pub mod slint_editor;
pub mod slint_hud;
pub mod slint_launcher;
pub mod slint_overlay;
mod slint_panel;
mod slint_platform;
mod slint_ui;

pub use quick_bar::{
    QuickBar, QuickBarLayout, QuickBarPolicy, QuickButton, QuickHit, QuickRelease,
};
pub use settings_overlay::{SettingsNav, SettingsOverlay, SettingsOverlayState, SettingsTab};
pub use settings_session::{
    GamepadRemapSetup, HudClip, MomentFilesDebug, PlayPanelKind, SettingsContext, SettingsSession,
    StorageRequest,
};
pub use slint_editor::{
    EditorChrome, EditorEvent, EditorInspector, EditorPicture, EditorPopup, EditorSelection,
    PRESET_ARROW, PopupKind, PresetCard, PresetDot, SlintTouchEditor,
};
pub use slint_launcher::{
    CARD_SIZE, ExportProfile, ImportShown, InputHintMode, LauncherSortMode, LauncherSpot,
    LauncherUiEvent, LayoutMode, PackageForm, PackageState, PatchData, ShownSettings,
    SlintLauncher, SortColumn,
};
#[cfg(not(target_arch = "wasm32"))]
pub use slint_launcher::{DetailsForm, IconEdit};
pub use slint_overlay::{
    About, GamepadPickerView, GamepadRemapRow, ModalSpot, PointerPhase, SettingsPresentation,
    SlintEvent, SlintOverlay, Storage,
};
