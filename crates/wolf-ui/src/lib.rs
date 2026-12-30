//! The compiled `.slint` files of the settings modal, the developer HUD and the game launcher.
//! Kept in a crate of its own: the generated Rust is some 11 MB, and compiling it inside
//! `wolf-host` made every edit of the host pay for it (3 GB of RAM in one rustc).
//!
//! `slint::include_modules!()` generates the items `ui/main.slint` exports. The root components,
//! each a window the host renders with Slint's software renderer into the overlay's pixel
//! buffer, are:
//!
//! - `SettingsModal`: the settings modal (its Controls, Touch, Display, Audio and System tabs
//!   are part of it).
//! - `DeveloperHud`: the developer HUD (its diagnostic panel and performance pill are part of it).
//! - `LauncherWindow`: the game launcher (its add, details, options, import and confirmation
//!   sheets are part of it).
//!
//! The item structs the windows exchange with the host are `GameItem`, `PatchItem`, `SaveCopy`, `OptionItem`,
//! `HudRowData`, `HudCellData`, `Label`, `Spot`, `GamepadRow` and `SliderTrack`; the globals `Pal`, `GameText`
//! and `Env` carry the palette, the game's text styling and the environment.
//!
//! The crate holds no behaviour. What the windows show, how input reaches them and how their
//! callbacks change the settings or the library lives in `wolf_host` (`slint_overlay`,
//! `slint_hud`, `slint_launcher`). The generated code is exempt from the workspace's lints.

#![allow(
    clippy::all,
    clippy::pedantic,
    clippy::cognitive_complexity,
    missing_docs,
    unsafe_code,
    unused_qualifications
)]

slint::include_modules!();

include!(concat!(env!("OUT_DIR"), "/menu_chars.rs"));

/// A family no window bakes in, so that Slint draws a text of it with the system's fonts.
const SYSTEM_FAMILY: &str = "EasyWolf system text";

/// What the `Typeface` global of a window answers for `text`: the menu face when it has every letter, else
/// the system's fonts, which each supply the letters they have.
#[must_use]
pub fn family_for(text: &str) -> slint::SharedString {
    let held = |c: char| c.is_control() || MENU_CHARS.binary_search(&c).is_ok();
    if text.chars().all(held) {
        slint::SharedString::default()
    } else {
        SYSTEM_FAMILY.into()
    }
}
