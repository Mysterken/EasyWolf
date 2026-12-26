//! The pickers of keys of the touch layout editor: "+ Add" and the inspector's "Bind". Both list
//! the shared catalog ([`ControlTarget::catalog`]) in category tabs, narrow it by what is typed in
//! the "Type or press key..." box, and take a physical key that is pressed while they are up.
//! The on-screen keyboard comes up only for a tap on the box, and what it types goes there.
//!
//! The chips are not stored: [`TouchEditor::popup_actions`] derives them from the tab and the query
//! each time, so what a press on chip `n` does is always what the chrome showed as chip `n`.

use super::{
    ControlTarget, NewControl, PopupAction, PopupKind, TargetCategory, TouchControlKind,
    TouchEditor,
};

/// The most characters the query takes.
const MAX_QUERY_CHARS: usize = 16;

/// One tab of a picker: the group of the catalog and its chips.
type Tab = (TargetCategory, Vec<PopupAction>);

impl TouchEditor {
    /// Whether the picker that is up lists keys (it has the tabs and the box), as "+ Add" and
    /// "Bind" do and "Presets" does not.
    pub(in crate::app) fn has_target_picker(&self) -> bool {
        matches!(self.popup, Some(PopupKind::Add | PopupKind::Bind))
    }

    /// Whether a physical key pressed now picks its key: a picker of keys is up.
    pub(in crate::app) fn captures_keys(&self) -> bool {
        self.has_target_picker()
    }

    /// Whether the soft keyboard is wanted: the label takes text, or a picker's box was tapped.
    pub(in crate::app) fn wants_text(&self) -> bool {
        self.label_editing || self.typing
    }

    /// Whether the picker's box takes what the keyboard types.
    pub(in crate::app) fn is_typing(&self) -> bool {
        self.typing
    }

    /// A tap on the picker's box. Every one asks for the keyboard: the player may have hidden it
    /// with the back gesture, which the app is not told of.
    pub(super) fn start_typing(&mut self) {
        if self.has_target_picker() {
            self.typing = true;
            self.keyboard_asked = true;
        }
    }

    /// The box gives the keyboard up.
    pub(in crate::app) fn stop_typing(&mut self) {
        self.typing = false;
    }

    /// Whether a field was tapped since the last call.
    pub(in crate::app) fn take_keyboard_request(&mut self) -> bool {
        std::mem::take(&mut self.keyboard_asked)
    }

    /// The tabs of the picker that is up with the catalog narrowed by the query, and each tab's
    /// chips.
    fn target_tabs(&self, kind: PopupKind) -> Vec<Tab> {
        let query = self.popup_query.trim();
        let make = |target: ControlTarget| match kind {
            PopupKind::Bind => PopupAction::Bind(target),
            _ => PopupAction::Add(NewControl::Button(target)),
        };
        let mut tabs: Vec<Tab> = ControlTarget::filter_catalog(&self.game_keys, query)
            .into_iter()
            .map(|group| {
                (
                    group.category,
                    group.targets.into_iter().map(make).collect(),
                )
            })
            .collect();
        if kind == PopupKind::Add && self.dpad_chip_offered(query) {
            // The D-pad goes right after the game's keys, as the last chip of their tab.
            match tabs.first_mut() {
                Some((TargetCategory::Game, chips)) => {
                    chips.push(PopupAction::Add(NewControl::Dpad));
                }
                _ => tabs.insert(
                    0,
                    (
                        TargetCategory::Game,
                        vec![PopupAction::Add(NewControl::Dpad)],
                    ),
                ),
            }
        }
        tabs
    }

    /// The layout has no D-pad and `query` does not rule the chip out.
    fn dpad_chip_offered(&self, query: &str) -> bool {
        let has_dpad = self
            .controls()
            .iter()
            .any(|control| control.kind == TouchControlKind::Dpad);
        let query = query.to_ascii_lowercase();
        !has_dpad && ["d-pad", "dpad"].iter().any(|name| name.contains(&query))
    }

    /// The chips of a picker of keys: the tab that is open, or every match of a query.
    pub(super) fn target_actions(&self, kind: PopupKind) -> Vec<PopupAction> {
        let tabs = self.target_tabs(kind);
        if !self.popup_query.trim().is_empty() {
            return tabs.into_iter().flat_map(|(_, chips)| chips).collect();
        }
        let at = self.popup_tab.min(tabs.len().saturating_sub(1));
        tabs.into_iter()
            .nth(at)
            .map(|(_, chips)| chips)
            .unwrap_or_default()
    }

    /// The tab labels the chrome shows and the one that is open. A query shows no tabs: its
    /// matches are listed across all of them.
    pub(super) fn tab_view(&self) -> (Vec<String>, usize) {
        let Some(kind) = self.popup.filter(|_| self.has_target_picker()) else {
            return (Vec::new(), 0);
        };
        if !self.popup_query.trim().is_empty() {
            return (Vec::new(), 0);
        }
        let tabs = self.target_tabs(kind);
        let open = self.popup_tab.min(tabs.len().saturating_sub(1));
        let labels = tabs
            .iter()
            .map(|(category, _)| category.short_label().to_owned())
            .collect();
        (labels, open)
    }

    /// A press on a tab of the picker.
    pub(super) fn pick_tab(&mut self, at: usize) {
        if self.has_target_picker() {
            self.popup_tab = at;
        }
    }

    /// Text for the query (the soft keyboard's): printable characters up to the limit.
    pub(in crate::app) fn type_query(&mut self, text: &str) {
        if !self.has_target_picker() {
            return;
        }
        for c in text.chars().filter(|c| !c.is_control()) {
            if self.popup_query.chars().count() < MAX_QUERY_CHARS {
                self.popup_query.push(c);
            }
        }
    }

    /// Backspace in the query. True when it took one away.
    pub(in crate::app) fn query_backspace(&mut self) -> bool {
        self.has_target_picker() && self.popup_query.pop().is_some()
    }

    /// Whether a query is typed.
    pub(in crate::app) fn has_query(&self) -> bool {
        self.has_target_picker() && !self.popup_query.trim().is_empty()
    }

    /// Enter on the query: the first chip it leaves is picked. False, the picker staying up, when
    /// nothing matches.
    pub(in crate::app) fn submit_query(&mut self) -> bool {
        let Some(kind) = self.popup.filter(|_| self.has_target_picker()) else {
            return false;
        };
        let Some(action) = self.target_actions(kind).first().copied() else {
            return false;
        };
        self.close_popup();
        self.run(action);
        true
    }

    /// A physical key (its `DirectInput` code) pressed while a picker of keys is up: it picks
    /// that key. True when it was taken.
    pub(in crate::app) fn capture_key(&mut self, dik: u8) -> bool {
        let target = ControlTarget::Dik(dik);
        let Some(kind) = self.popup.filter(|_| self.has_target_picker()) else {
            return false;
        };
        if !target.is_valid() {
            return false;
        }
        self.close_popup();
        self.run(match kind {
            PopupKind::Bind => PopupAction::Bind(target),
            _ => PopupAction::Add(NewControl::Button(target)),
        });
        true
    }
}
