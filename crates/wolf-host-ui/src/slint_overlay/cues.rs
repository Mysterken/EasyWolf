//! What a change of the modal's values sounds like ([`wolf_host::ui_feedback::UiCue`]): a switch
//! latches, a tab, a choice or the selected row ticks, and a slider is silent (it moves in many
//! small steps, and a tick for each would be a buzz).

use wolf_host::ui_feedback::UiCue;

use super::Values;

impl Values {
    /// The cue of the change from `self` to `next`: a switch that flipped is the stronger of the
    /// two, then a tab, a choice or a selected row that moved; `None` when only sliders moved, or
    /// nothing did. A row that lost its selection (a finger took the ring away) is not a step.
    pub(super) fn cue_to(&self, next: &Self) -> Option<UiCue> {
        let switched = [
            self.left_handed != next.left_handed,
            self.haptics != next.haptics,
            self.tap_assist != next.tap_assist,
            self.tap_to_walk != next.tap_to_walk,
            self.tap_to_interact != next.tap_to_interact,
            self.probe_taps != next.probe_taps,
            self.margin_taps != next.margin_taps,
            self.two_finger_cancel != next.two_finger_cancel,
            self.quick_bar != next.quick_bar,
            self.extend_map != next.extend_map,
            self.frame_interpolation != next.frame_interpolation,
            self.subpixel_scrolling != next.subpixel_scrolling,
            self.developer_options != next.developer_options,
            self.no_clip != next.no_clip,
            self.fast_forward_latch != next.fast_forward_latch,
            self.show_collision != next.show_collision,
            self.show_event_ids != next.show_event_ids,
            self.auto_check_updates != next.auto_check_updates,
            self.ui_sounds != next.ui_sounds,
        ];
        if switched.into_iter().any(|flipped| flipped) {
            return Some(UiCue::ToggleLatch);
        }
        let stepped = [
            self.tab != next.tab,
            next.focused_row >= 0 && self.focused_row != next.focused_row,
            self.pad_layout != next.pad_layout,
            self.dpad_style != next.dpad_style,
            self.tap_dash_mode != next.tap_dash_mode,
            self.scale_mode != next.scale_mode,
            self.texture_filter != next.texture_filter,
            self.hud_mode != next.hud_mode,
            self.hud_corner != next.hud_corner,
            self.ui_size != next.ui_size,
            self.theme_mode != next.theme_mode,
            self.portrait_position != next.portrait_position,
            self.vsync_mode != next.vsync_mode,
            self.camera_smoothing != next.camera_smoothing,
            self.soundfont != next.soundfont,
            self.gamepad_layout != next.gamepad_layout,
            self.key_confirm != next.key_confirm,
            self.key_cancel != next.key_cancel,
            self.key_sub != next.key_sub,
        ];
        stepped
            .into_iter()
            .any(|moved| moved)
            .then_some(UiCue::FocusTick)
    }
}

impl super::SlintOverlay {
    /// What the player's moves in the modal asked for since the last call: a thud when it opened or
    /// began to close, a latch for a switch, a tick for a tab, a choice or the selected row. Several
    /// moves in one frame are all listed; the front end plays the strongest ([`UiCue::strongest`]).
    /// A modal at rest raises none.
    pub fn take_ui_cues(&mut self) -> Vec<UiCue> {
        self.cues.take()
    }

    /// The modal has opened: the steps of setting it up are not the player's, and what it raised
    /// before is forgotten; it opened with one thud.
    pub(super) fn announce_sheet(&mut self) {
        self.cues.clear();
        self.cues.push(UiCue::SheetThud);
    }
}
