//! The Rust side of the `.slint` files lives in the `wolf-ui` crate (one compilation holds the
//! settings modal and the game launcher); the host takes the types it uses from there.

pub(crate) use wolf_ui::{
    DeveloperHud, Env, GameItem, HudCellData, HudRowData, Label, LauncherWindow, OptionItem, Pal,
    PatchItem, SettingsModal, Shown, SliderTrack, Spot, TabEntry,
};

#[cfg(test)]
pub(crate) use wolf_ui::GameText;
