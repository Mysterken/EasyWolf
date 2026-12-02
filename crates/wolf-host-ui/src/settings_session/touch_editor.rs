// crates/wolf-host-ui/src/settings_session/touch_editor.rs
//! The session's side of the Controls tab's "Customize Touch Layout" button: whether the front end
//! offers it, and the press that asks it to open the live touch layout editor.
//!
//! The editor itself is the front end's (it owns the touch pad, the paused game and the game's
//! `controls.toml`); the session only shows the button while the front end says it can be used, closes
//! the modal when it is pressed and reports the press once
//! ([`SettingsSession::take_touch_editor_request`]).

use super::SettingsSession;

/// Whether the button is offered, and whether it was pressed since the front end last asked.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct TouchEditorEntry {
    available: bool,
    requested: bool,
}

impl TouchEditorEntry {
    /// The button was pressed: remembers the request. False, and nothing remembered, for a press
    /// while the button is not offered (a stale frame); the modal closes when it is true.
    pub(super) fn press(&mut self) -> bool {
        self.requested |= self.available;
        self.available
    }
}

impl SettingsSession {
    /// Offers the Controls tab's "Customize Touch Layout" button (`true`) or takes it away (`false`,
    /// the default). The front end offers it only for a running game whose pad the pack does not
    /// lock off and that is not played with the pointer alone; the button is also left out of a
    /// settings page that is not a game's.
    pub fn set_touch_editor_available(&mut self, available: bool) {
        self.touch_editor.available = available;
        if !available {
            self.touch_editor.requested = false;
        }
        self.push_touch_editor();
    }

    /// Whether the button is offered by the front end ([`Self::set_touch_editor_available`]).
    pub fn is_touch_editor_available(&self) -> bool {
        self.touch_editor.available
    }

    /// True once per press of "Customize Touch Layout": the modal has closed itself, and the front
    /// end then opens the editor.
    pub fn take_touch_editor_request(&mut self) -> bool {
        std::mem::take(&mut self.touch_editor.requested)
    }

    /// Hands the open modal the button: only on a game's own settings page.
    pub(super) fn push_touch_editor(&mut self) {
        let shown = self.touch_editor.available
            && matches!(self.context, super::SettingsContext::Game { .. });
        if let Some(slint) = &mut self.slint {
            slint.set_touch_editor_available(shown);
        }
    }
}
