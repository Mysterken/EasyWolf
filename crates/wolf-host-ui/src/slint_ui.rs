//! The Rust side of the `.slint` files lives in the `wolf-ui` crate (one compilation holds the
//! settings modal and the game launcher); the host takes the types it uses from there.

pub(crate) use wolf_ui::{
    DeveloperHud, Env, GameItem, GamepadRow, HistoryRow, HudCellData, HudRowData, Label,
    LauncherWindow, MomentRow, Motion, OptionItem, Pal, PatchItem, PlayPanel, SaveCopy, SaveRow,
    SettingsModal, SheetControl, SheetKeys, Shown, SliderTrack, Spot, TabEntry, TouchEditor,
};

#[cfg(test)]
pub(crate) use wolf_ui::GameText;

/// When a window's highlights and pages start to glide (`Motion`): not in the frame it first
/// shows, nor while the tab it opens on is being measured, or they would glide to where they
/// already belong. A frame is drawn first (`Armed`), and the next [`Glide::tick`] after it, which
/// is when the component has placed its highlights, turns the glides on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Glide {
    /// No frame drawn yet.
    #[default]
    Off,
    /// A frame is drawn; the glides start at the next clock tick.
    Armed,
    /// The glides are on.
    On,
}

impl Glide {
    /// A frame was drawn.
    pub(crate) fn drawn(&mut self) {
        if *self == Self::Off {
            *self = Self::Armed;
        }
    }

    /// Whether the next clock tick turns the glides on.
    pub(crate) fn is_armed(self) -> bool {
        self == Self::Armed
    }

    /// The clock ticked: true when the glides are to be turned on now.
    pub(crate) fn tick(&mut self) -> bool {
        let start = *self == Self::Armed;
        if start {
            *self = Self::On;
        }
        start
    }
}
