//! The game sheet as the host drives it: asking for a game's saves and patches when its sheet
//! comes up, and walking its controls with a keyboard or a controller. What a press does is the
//! component's (`activate` in `ui/launcher/game_sheet/sheet.slint`), for a finger and a key alike.

use super::*;
use crate::slint_ui::{SheetControl, SheetKeys};

/// A control of the sheet: what it is, and which save, patch, copy or tab.
pub(super) type Control = (SheetControl, i32);

/// The layout with saves and patches side by side, and no tabs.
const SIDE_BY_SIDE: i32 = 0;

/// Where the keys stand on the sheet.
#[derive(Debug, Default)]
pub(super) struct SheetState {
    /// The game whose saves and patches were asked for.
    announced: Option<usize>,
    /// The control the keys are on, `None` for the main button.
    focus: Option<Control>,
    /// Its place in the order, for when it goes away.
    place: usize,
}

impl SlintLauncher {
    /// Whether the game sheet is up.
    pub(super) fn sheet_up(&self) -> bool {
        self.ui.get_action_open()
            || self.ui.get_saves_game() >= 0
            || self.ui.get_patches_game() >= 0
    }

    /// Whether the keys are on the game sheet: it is up with no question over it.
    pub fn sheet_has_keys(&self) -> bool {
        let ui = &self.ui;
        self.sheet_up()
            && !(ui.get_menu_open()
                || ui.get_confirm_remove_open()
                || ui.get_add_open()
                || ui.get_options_open()
                || ui.get_edit_open()
                || ui.get_export_open()
                || ui.get_drop_open()
                || ui.get_add_patch_open()
                || ui.get_import_saves_open()
                || ui.get_confirm_remove_patch() >= 0
                || ui.get_confirm_saves_open()
                || ui.get_shared_ask_open()
                || ui.get_post_extract_archive_open()
                || ui.get_duplicate_open())
    }

    /// Puts a sheet that is not up yet on tab `tab`.
    pub(super) fn sheet_on_tab(&mut self, tab: i32) {
        if !self.sheet_up() {
            self.reset_sheet();
            self.ui.set_sheet_tab(tab);
            self.ui.set_action_open(true);
        }
    }

    /// The sheet as a game's opens: the newest save's copies out, no question, no menu, the keys
    /// on the main button.
    pub(super) fn reset_sheet(&mut self) {
        self.ui.set_sheet_tab(0);
        self.ui.set_sheet_expanded(-2);
        self.ui.set_sheet_asked(-1);
        self.ui.global::<SheetKeys<'_>>().set_menu_patch(-1);
        self.sheet.focus = None;
        self.sheet.place = 0;
    }

    /// The controls of the sheet, in the order the keys walk them.
    pub(super) fn sheet_order(&self) -> Vec<Control> {
        use SheetControl as C;
        let ui = &self.ui;
        let item = ui.get_action_item();
        let menu = ui.global::<SheetKeys<'_>>().get_menu_patch();
        let count = index(self.patches.len());
        if menu >= 0 {
            let mut order = Vec::new();
            if menu > 0 {
                order.push((C::MoveUp, menu));
            }
            if menu + 1 < count {
                order.push((C::MoveDown, menu));
            }
            order.push((C::RemovePatch, menu));
            return order;
        }
        if ui.get_sheet_asked() >= 0 {
            return vec![(C::RestoreCancel, 0), (C::RestoreConfirm, 0)];
        }
        if item.is_installable {
            return vec![(C::Play, 0), (C::Close, 0), (C::Remove, 0)];
        }
        let mut order = vec![
            (C::Play, 0),
            (C::Close, 0),
            (C::Favorite, 0),
            (C::Settings, 0),
            (C::Edit, 0),
        ];
        let optional = [
            (ui.get_sheet_package_shown(), C::Package),
            (ui.get_sheet_home_shown(), C::Home),
            (ui.get_sheet_extract_shown(), C::Extract),
        ];
        order.extend(
            optional
                .into_iter()
                .filter(|(shown, _)| *shown)
                .map(|(_, control)| (control, 0)),
        );
        let wide = ui.get_sheet_layout() == SIDE_BY_SIDE;
        let tab = ui.get_sheet_tab_shown();
        if !wide {
            order.push((C::Tab, tab));
        }
        if ui.get_sheet_saves_shown() && (wide || tab == 0) {
            self.saves_order(&mut order, wide, item.id);
        }
        if ui.get_sheet_patches_shown() && (wide || tab == 1) {
            let loaded = ui.get_patches_game() == item.id;
            if loaded {
                for at in 0..count {
                    order.push((C::PatchSwitch, at));
                    order.push((C::PatchMenu, at));
                }
            }
            order.push((C::AddPatch, 0));
            if loaded && self.patches.iter().any(|patch| patch.enabled) {
                order.push((C::ResetPatches, 0));
            }
        }
        if wide || tab == 2 {
            order.push((C::Remove, 0));
        }
        order
    }

    /// The saves' part of [`Self::sheet_order`]: the buttons are under the list side by side, and
    /// over it in a tab.
    fn saves_order(&self, order: &mut Vec<Control>, wide: bool, game: i32) {
        use SheetControl as C;
        let loaded = self.ui.get_saves_game() == game;
        let mut rows = Vec::new();
        if loaded {
            let open = self.ui.get_sheet_open_row();
            for (at, save) in self.saves.rows.iter().enumerate() {
                if save.copies.is_empty() {
                    continue;
                }
                rows.push((C::Save, index(at)));
                if index(at) == open {
                    rows.extend(save.copies.iter().map(|copy| (C::Restore, index(copy.at))));
                }
            }
        }
        let mut buttons = vec![(C::ImportSaves, 0)];
        if loaded && self.saves.can_export {
            buttons.push((C::ExportSaves, 0));
        }
        if loaded && self.ui.get_saves_can_undo() {
            buttons.push((C::UndoImport, 0));
        }
        if wide {
            order.extend(rows);
            order.extend(buttons);
        } else {
            order.extend(buttons);
            order.extend(rows);
        }
    }

    /// The control the keys are on.
    pub(super) fn sheet_focus(&self) -> Control {
        self.sheet.focus.unwrap_or((SheetControl::Play, 0))
    }

    /// Keeps the keys on a control that is there, and tells the sheet which one and whether to
    /// ring it (a finger has no focus).
    pub(super) fn sync_sheet_focus(&mut self) {
        if !self.sheet_up() {
            return;
        }
        let order = self.sheet_order();
        let focus = self.sheet_focus();
        let at = match order.iter().position(|control| *control == focus) {
            Some(at) => at,
            // A menu or a question takes the keys to its first choice.
            None if self.ui.get_sheet_asked() >= 0
                || self.ui.global::<SheetKeys<'_>>().get_menu_patch() >= 0 =>
            {
                0
            }
            None => self.sheet.place.min(order.len().saturating_sub(1)),
        };
        self.put_sheet_focus(&order, at);
    }

    fn put_sheet_focus(&mut self, order: &[Control], at: usize) {
        let Some(&(control, number)) = order.get(at) else {
            return;
        };
        self.sheet.focus = Some((control, number));
        // The place to come back to once a menu or a question is gone is the one under it.
        if self.ui.get_sheet_asked() < 0 && self.ui.global::<SheetKeys<'_>>().get_menu_patch() < 0 {
            self.sheet.place = at;
        }
        let ring = self.ui.get_input_hint_mode() != 0;
        let keys = self.ui.global::<SheetKeys<'_>>();
        keys.set_focus(control);
        keys.set_focus_at(number);
        keys.set_ring(ring);
    }

    /// Moves the keys `steps` controls on (back with a negative number), stopping at the ends.
    pub(super) fn step_sheet(&mut self, steps: isize) {
        self.sync_sheet_focus();
        let order = self.sheet_order();
        let focus = self.sheet_focus();
        let now = order.iter().position(|control| *control == focus);
        let next = now
            .unwrap_or(0)
            .saturating_add_signed(steps)
            .min(order.len().saturating_sub(1));
        if now != Some(next) {
            self.put_sheet_focus(&order, next);
            self.cues.push(UiCue::FocusTick);
            self.fresh = true;
        }
    }

    /// Left or right: on the tabs it changes the tab, elsewhere it walks the controls.
    pub(super) fn sheet_sideways(&mut self, steps: isize) {
        self.sync_sheet_focus();
        if self.sheet_focus().0 != SheetControl::Tab {
            self.step_sheet(steps);
            return;
        }
        let tabs: Vec<i32> = [
            (self.ui.get_sheet_saves_shown(), 0),
            (self.ui.get_sheet_patches_shown(), 1),
            (true, 2),
        ]
        .into_iter()
        .filter_map(|(shown, tab)| shown.then_some(tab))
        .collect();
        let shown = self.ui.get_sheet_tab_shown();
        let now = tabs.iter().position(|tab| *tab == shown).unwrap_or(0);
        let next = now
            .saturating_add_signed(steps)
            .min(tabs.len().saturating_sub(1));
        if next != now {
            self.ui.set_sheet_tab(tabs[next]);
            self.sheet.focus = Some((SheetControl::Tab, tabs[next]));
            self.sync_sheet_focus();
            self.cues.push(UiCue::FocusTick);
            self.fresh = true;
        }
    }

    /// Presses the control the keys are on.
    pub(super) fn press_sheet(&mut self) {
        self.sync_sheet_focus();
        let (control, at) = self.sheet_focus();
        self.ui.invoke_sheet_activate(control, at);
        self.sync_sheet_focus();
        self.fresh = true;
    }

    /// Asks the host for the saves and patches of a sheet that came up without them.
    pub(super) fn announce_sheet(&mut self, events: &mut Vec<LauncherUiEvent>) {
        let item = self.ui.get_action_item();
        let game = place(item.id).filter(|_| self.sheet_up() && !item.is_installable);
        if !self.sheet_up() {
            // The next sheet starts afresh.
            self.sheet.announced = None;
            self.sheet.focus = None;
            return;
        }
        if game != self.sheet.announced {
            self.sheet.announced = game;
            if let Some(game) = game {
                if self.ui.get_sheet_saves_shown() && self.ui.get_saves_game() != index(game) {
                    events.push(LauncherUiEvent::OpenSaves(game));
                }
                if self.ui.get_sheet_patches_shown() && self.ui.get_patches_game() != index(game) {
                    events.push(LauncherUiEvent::OpenPatches(game));
                }
            }
        }
        self.sync_sheet_focus();
    }
}
