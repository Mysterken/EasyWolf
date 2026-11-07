// crates/wolf-host/src/slint_ui.rs
//! The Rust side of the `.slint` files: one compilation (`ui/main.slint`, see `build.rs`) holds the
//! settings modal and the game launcher, because `slint::include_modules!` reads a single output.

#[allow(
    clippy::all,
    clippy::pedantic,
    missing_docs,
    unsafe_code,
    unused_qualifications
)]
mod generated {
    slint::include_modules!();
}

pub(crate) use generated::{
    DeveloperHud, Env, GameItem, HudCellData, HudRowData, Label, LauncherWindow, OptionItem, Pal,
    PatchItem, SettingsModal, SliderTrack, Spot,
};

#[cfg(test)]
pub(crate) use generated::GameText;
