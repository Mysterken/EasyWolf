//! The launcher's actions and dialogs: the primary press, the saves and patches sheets,
//! the confirmations, the back key, and the search text input.

use super::*;
use crate::slint_ui::{SaveRow, SheetKeys};
use slint::{ModelRc, VecModel};
use wolf_text::tr;

impl SlintLauncher {
    /// The controller's confirm button: it answers the sheet or the question that is up with its
    /// main button (play, install, allow, keep), and with none up it starts the game under the
    /// focus, or opens the sheet of an archive to install. A question whose main button deletes
    /// something is not answered: that stays a touch. True when it did something.
    pub fn press_primary(&mut self) -> bool {
        if self.sheet_has_keys() {
            self.press_sheet();
            return true;
        }
        let ui = &self.ui;
        let mut events = self.events.borrow_mut();
        if ui.get_shared_ask_open() {
            ui.set_shared_ask_open(false);
            events.push(LauncherUiEvent::AllowSharedFolder);
        } else if ui.get_post_extract_archive_open() {
            // The archive is kept; deleting it is for a finger.
            ui.set_post_extract_archive_open(false);
            events.push(LauncherUiEvent::KeepArchive);
        } else if self.has_dialog() {
            return false;
        } else if self.update_focus > 0 {
            events.push(if self.update_focus == 1 {
                LauncherUiEvent::ViewUpdate
            } else {
                LauncherUiEvent::DismissUpdate
            });
        } else {
            drop(events);
            let Some(at) = self.activate_focused() else {
                return false;
            };
            let Some(game) = self.games.get(at) else {
                return false;
            };
            if game.installable {
                self.set_action_game(at);
                self.ui.set_action_open(true);
            } else {
                self.events.borrow_mut().push(LauncherUiEvent::Launch(at));
            }
        }
        self.fresh = true;
        true
    }

    /// The controller's Y button: the sheet of the game under the focus.
    pub fn open_focused_actions(&mut self) -> bool {
        if self.has_dialog() {
            return false;
        }
        let Some(at) = self.activate_focused() else {
            return false;
        };
        self.set_action_game(at);
        self.ui.set_action_open(true);
        self.fresh = true;
        true
    }

    /// The controller's X button: opens the search row, or closes it with its text cleared.
    pub fn toggle_search(&mut self) {
        if self.has_dialog() || self.ui.get_library_count() == 0 {
            return;
        }
        if self.ui.get_search_open() {
            self.ui.set_search_open(false);
            self.ui.set_search_text(SharedString::new());
            self.apply_search();
        } else {
            self.ui.invoke_open_search();
        }
        self.fresh = true;
    }

    /// The controller's Select button: the shelf becomes the list and the list the shelf.
    pub fn toggle_layout(&mut self) {
        let next = match self.layout_mode() {
            LayoutMode::Grid => LayoutMode::List,
            LayoutMode::List => LayoutMode::Grid,
        };
        self.set_layout_mode(next);
        let at = self.focused;
        self.ui.invoke_reveal_card(at);
        self.cues.push(UiCue::ToggleLatch);
    }

    /// The controller's shoulder buttons: the order of the games steps on (`forward`) or back.
    pub fn step_sort(&mut self, forward: bool) {
        let now = LauncherSortMode::from_index(self.ui.get_sort_mode());
        let next = now.stepped(if forward { 1 } else { -1 });
        self.ui.set_sort_mode(next as i32);
        self.apply_search();
        self.cues.push(UiCue::FocusTick);
        self.fresh = true;
    }

    /// Keeps the focus on a card that is shown: the first when there was none, the last when the
    /// cards got fewer.
    pub(super) fn keep_focus(&mut self) {
        self.leave_update();
        let count = self.shown_count();
        let at = if count == 0 {
            -1
        } else {
            self.focused.clamp(0, count - 1)
        };
        self.focused = at;
        self.ui.set_focused_index(at);
    }

    /// Whether the menu of a right click is up.
    pub fn menu_is_open(&self) -> bool {
        self.ui.get_menu_open()
    }

    /// The panel of the menu in window pixels: `(x, y, width, height)`.
    pub fn menu_rect(&self) -> (i32, i32, i32, i32) {
        let ui = &self.ui;
        // Window coordinates are far inside an `i32`.
        #[allow(clippy::cast_possible_truncation)]
        let px = |logical: f32| (logical * self.scale).round() as i32;
        (
            px(ui.get_menu_x()),
            px(ui.get_menu_y()),
            px(ui.get_menu_w()),
            px(ui.get_menu_h()),
        )
    }

    /// Opens the details sheet of the game under the focus. False when there is none, or it is
    /// an archive to unpack first, or something is already up or being typed.
    pub fn open_focused_details(&mut self) -> bool {
        let Some(at) = self.focused_for_key() else {
            return false;
        };
        if self.games.get(at).is_none_or(|game| game.installable) {
            return false;
        }
        self.set_action_game(at);
        self.ui.invoke_open_edit();
        self.fresh = true;
        true
    }

    /// Asks whether to remove the game under the focus. False as [`Self::open_focused_details`].
    pub fn ask_focused_remove(&mut self) -> bool {
        let Some(at) = self.focused_for_key() else {
            return false;
        };
        self.set_action_game(at);
        self.ui.set_confirm_item(self.ui.get_action_item());
        self.ui.set_confirm_remove_open(true);
        self.fresh = true;
        true
    }

    fn focused_for_key(&self) -> Option<usize> {
        if self.has_dialog() || self.wants_text_input() {
            return None;
        }
        self.activate_focused()
    }

    /// Opens the search and puts the cursor in it. False with no game to search, or with
    /// something up or being typed.
    pub fn open_search(&mut self) -> bool {
        if self.has_dialog() || self.wants_text_input() || self.ui.get_library_count() == 0 {
            return false;
        }
        self.ui.invoke_open_search();
        self.fresh = true;
        true
    }

    /// Whether the game sheet offers the saves of its game.
    pub fn saves_shown_on_sheet(&self) -> bool {
        self.ui.get_sheet_saves_shown()
    }

    /// Whether the game sheet offers the patches of its game.
    pub fn patches_shown_on_sheet(&self) -> bool {
        self.ui.get_sheet_patches_shown()
    }

    /// Says whether the work shown can be cancelled: its cancel button shows only then. Taking
    /// the work off the screen ([`Self::set_import`] with `None`) makes the next work
    /// cancellable again.
    pub fn set_import_cancellable(&mut self, cancellable: bool) {
        self.ui.set_import_cancellable(cancellable);
        self.fresh = true;
    }

    /// Whether the Cancel button of the work shown is up.
    pub fn import_cancellable(&self) -> bool {
        self.ui.get_import_cancellable()
    }

    /// Whether a message (an error or a notice) shows at the bottom.
    pub fn has_message(&self) -> bool {
        self.ui.get_has_message()
    }

    /// Whether the progress of work shows.
    pub fn is_importing(&self) -> bool {
        self.ui.get_is_importing()
    }

    /// Whether the progress shown has no total (a bar that sweeps, no percentage).
    pub fn is_import_indeterminate(&self) -> bool {
        self.ui.get_import_indeterminate()
    }

    /// How long a notice (good news) shows before it goes by itself.
    pub const NOTICE_SECONDS: u64 = 4;

    /// Shows `message` at the bottom (as good news when `notice`), or takes it away with `None`.
    pub fn set_message(&mut self, message: Option<&str>, notice: bool) {
        self.message_is_notice = notice;
        self.ui.set_message_is_notice(notice);
        self.notice_expires_at = (message.is_some() && notice)
            .then(|| slint_platform::now() + Duration::from_secs(Self::NOTICE_SECONDS));
        match message {
            Some(text) => {
                self.texts.message = text.to_owned();
                self.ui.set_message(self.label(text, 13.0));
                self.ui.set_has_message(true);
            }
            None => {
                self.texts.message.clear();
                self.ui.set_has_message(false);
            }
        }
    }

    /// Loads the saves of game `game` (an index of the list) into its sheet, opening the sheet on
    /// them when it is not up. [`Self::set_saves`] says what they are.
    pub fn show_saves(&mut self, game: usize, can_undo: bool) {
        self.sheet_on_tab(0);
        self.set_action_game(game);
        self.ui.set_import_saves_open(false);
        self.ui.set_saves_can_undo(can_undo);
        self.ui.set_saves_game(index(game));
        self.fresh = true;
    }

    /// Says whether there is an import of saves to undo, as the saves changed.
    pub fn update_saves(&mut self, can_undo: bool) {
        self.ui.set_saves_can_undo(can_undo);
    }

    /// Says whether the game sheet offers a home screen shortcut.
    pub fn set_home_shortcuts_available(&mut self, available: bool) {
        self.ui.set_home_shortcuts_available(available);
    }

    /// Lists the saves of the sheet's game. A question about a copy closes: the list it pointed
    /// into changed.
    pub fn set_saves(&mut self, saves: &SavesShown) {
        let rows: Vec<SaveRow> = saves
            .rows
            .iter()
            .map(|row| SaveRow {
                name: SharedString::from(row.name.as_str()),
                when: SharedString::from(row.when.as_str()),
                newest: row.newest,
                copies: ModelRc::new(VecModel::from(
                    row.copies
                        .iter()
                        .map(|copy| SaveCopy {
                            when: SharedString::from(copy.when.as_str()),
                            at: index(copy.at),
                        })
                        .collect::<Vec<_>>(),
                )),
            })
            .collect();
        let opens = saves
            .rows
            .iter()
            .position(|row| row.newest && !row.copies.is_empty());
        self.ui.set_saves(ModelRc::new(VecModel::from(rows)));
        self.ui.set_newest_save_row(opens.map_or(-1, index));
        self.ui.set_saves_can_export(saves.can_export);
        self.ui.set_sheet_asked(-1);
        self.saves = saves.clone();
        self.fresh = true;
    }

    /// The saves the sheet lists.
    pub fn saves(&self) -> &SavesShown {
        &self.saves
    }

    /// The game whose saves sheet is up.
    pub fn saves_game(&self) -> Option<usize> {
        place(self.ui.get_saves_game())
    }

    /// Loads the patches of game `game` into its sheet, the top one first, opening the sheet on
    /// them when it is not up.
    pub fn show_patches(&mut self, game: usize, patches: &[PatchData]) {
        self.sheet_on_tab(1);
        self.set_action_game(game);
        self.ui.set_add_patch_open(false);
        self.ui.set_confirm_remove_patch(-1);
        self.set_patches(patches);
        self.ui.set_patches_game(index(game));
    }

    /// Replaces the patches the sheet lists, as one changed. A question about a patch that is
    /// gone closes.
    pub fn set_patches(&mut self, patches: &[PatchData]) {
        self.patches = patches.to_vec();
        if place(self.ui.get_confirm_remove_patch()).is_some_and(|at| at >= patches.len()) {
            self.ui.set_confirm_remove_patch(-1);
        }
        self.ui
            .set_patches_any_enabled(patches.iter().any(|patch| patch.enabled));
        self.rebuild_patches();
    }

    /// The game whose patches sheet is up.
    pub fn patches_game(&self) -> Option<usize> {
        place(self.ui.get_patches_game())
    }

    /// The patches the sheet lists.
    pub fn patches(&self) -> &[PatchData] {
        &self.patches
    }

    /// Asks whether to replace the saves of the game with the `files` files of the pick called
    /// `name`: the answer comes as [`LauncherUiEvent::ConfirmSavesImport`] or
    /// [`LauncherUiEvent::DeclineSavesImport`].
    pub fn ask_import_saves(&mut self, files: usize, name: &str) {
        let title = if files == 1 {
            tr::dialogs_replace_file_question(name)
        } else {
            tr::dialogs_replace_files_question(files, name)
        };
        self.ask_saves_question(
            title,
            tr::dialogs_saves_backup_note(),
            (tr::dialogs_cancel(), tr::dialogs_replace()),
        );
    }

    /// Asks whether to import the `files` saves the game came with: the answer comes as
    /// [`LauncherUiEvent::ConfirmSavesImport`] or [`LauncherUiEvent::DeclineSavesImport`].
    pub fn ask_own_saves(&mut self, files: usize) {
        let title = if files == 1 {
            tr::dialogs_own_save_question().to_owned()
        } else {
            tr::dialogs_own_saves_question(files)
        };
        let note = if files == 1 {
            tr::dialogs_own_save_note()
        } else {
            tr::dialogs_own_saves_note()
        };
        self.ask_saves_question(title, note, (tr::dialogs_not_now(), tr::dialogs_import()));
    }

    fn ask_saves_question(&mut self, title: String, detail: &str, buttons: (&str, &str)) {
        self.ui.set_confirm_saves_detail(detail.into());
        self.ui.set_confirm_saves_keep(buttons.0.into());
        self.ui.set_confirm_saves_accept(buttons.1.into());
        self.ui.set_confirm_saves_title(self.label(&title, 17.0));
        self.texts.confirm_saves_title = title;
        self.ui.set_confirm_saves_open(true);
    }

    /// Asks whether to delete the archive `archive` (shown by its name or path) of the game `title`
    /// that was just unpacked into the library: the answer comes as
    /// [`LauncherUiEvent::DeleteArchive`] or [`LauncherUiEvent::KeepArchive`].
    pub fn ask_delete_archive(&mut self, title: &str, archive: &str) {
        self.ui
            .set_post_extract_heading(SharedString::from(tr::dialogs_game_installed()));
        self.ask_delete_archive_sheet(title, archive);
    }

    /// [`Self::ask_delete_archive`] for a `.zip` that was unpacked in place ("Game Extracted!").
    pub fn ask_delete_zip(&mut self, title: &str, archive: &str) {
        self.ui
            .set_post_extract_heading(SharedString::from(tr::dialogs_game_extracted()));
        self.ask_delete_archive_sheet(title, archive);
    }

    /// Asks about a game being added that is in the library already (`message` words it, with the
    /// title of the game the library has): the answer comes as [`LauncherUiEvent::DuplicateCancel`],
    /// [`LauncherUiEvent::DuplicateKeepBoth`] or, when `can_replace` and not `exact`,
    /// [`LauncherUiEvent::DuplicateReplace`].
    pub fn ask_duplicate(&mut self, message: &str, exact: bool, can_replace: bool) {
        self.texts.duplicate_message = message.to_owned();
        self.ui.set_duplicate_message(self.label(message, 13.0));
        self.ui.set_duplicate_exact(exact);
        self.ui.set_duplicate_can_replace(can_replace);
        self.ui.set_duplicate_open(true);
        self.fresh = true;
    }

    pub(super) fn ask_delete_archive_sheet(&mut self, title: &str, archive: &str) {
        let quoted = format!("'{title}'");
        self.ui.set_post_extract_title(self.label(&quoted, 14.0));
        self.texts.post_extract_game = title.to_owned();
        self.ui
            .set_post_extract_archive_path(SharedString::from(archive));
        self.ui.set_post_extract_archive_open(true);
    }

    /// Asks once whether the games may be kept in `games_dir` (the shared folder): the answer
    /// comes as [`LauncherUiEvent::AllowSharedFolder`] or [`LauncherUiEvent::SkipSharedFolder`].
    /// Nothing is asked over another question.
    pub fn ask_shared_folder(&mut self, games_dir: &str) {
        if self.has_dialog() {
            return;
        }
        self.ui
            .set_shared_ask_text(SharedString::from(tr::dialogs_shared_folder_question(
                games_dir,
            )));
        self.ui.set_shared_ask_open(true);
    }

    /// The text of the game sheet's first row ("Play" or "Install Game").
    #[cfg(test)]
    pub(super) fn play_row_text(&self) -> String {
        self.ui.get_play_row_text().to_string()
    }

    /// Whether the game sheet shows the saves and the patches of its game.
    #[cfg(test)]
    pub(super) fn sheet_parts_shown(&self) -> (bool, bool) {
        (
            self.ui.get_sheet_saves_shown(),
            self.ui.get_sheet_patches_shown(),
        )
    }

    /// Closes the question [`SlintLauncher::ask_duplicate`] put, when the answer came by another
    /// way than a tap on one of its buttons.
    pub fn close_duplicate(&mut self) {
        self.ui.set_duplicate_open(false);
    }

    /// Whether a sheet or a question is up over the library.
    pub fn has_dialog(&self) -> bool {
        let ui = &self.ui;
        ui.get_action_open()
            || ui.get_menu_open()
            || ui.get_confirm_remove_open()
            || ui.get_add_open()
            || ui.get_options_open()
            || ui.get_edit_open()
            || ui.get_export_open()
            || ui.get_drop_open()
            || ui.get_saves_game() >= 0
            || ui.get_patches_game() >= 0
            || ui.get_confirm_saves_open()
            || ui.get_shared_ask_open()
            || ui.get_post_extract_archive_open()
            || ui.get_duplicate_open()
    }

    /// Which sheets and questions are up, a bit each. A sheet that opens or closes (by a touch, a
    /// key or the host) changes it, whoever did it.
    fn sheet_mask(&self) -> u32 {
        let ui = &self.ui;
        let up = [
            ui.get_action_open(),
            ui.get_confirm_remove_open(),
            ui.get_add_open(),
            ui.get_options_open(),
            ui.get_edit_open(),
            ui.get_export_open(),
            ui.get_drop_open(),
            ui.get_confirm_saves_open(),
            ui.get_shared_ask_open(),
            ui.get_post_extract_archive_open(),
            ui.get_duplicate_open(),
            ui.get_add_patch_open(),
            ui.get_import_saves_open(),
            ui.get_confirm_remove_patch() >= 0,
        ];
        up.into_iter()
            .enumerate()
            .fold(0, |mask, (bit, on)| mask | (u32::from(on) << bit))
    }

    /// What the player's moves asked for since the last call, oldest first: a tick for the focus
    /// that moved, a latch for a patch or a favorite switched or the layout turned, a thud for a
    /// sheet that came up or went away, a chime for a game that was started. Several in one frame
    /// are all listed; the front end plays the strongest ([`UiCue::strongest`]) under the player's
    /// volume and `haptics` settings. A library at rest raises none.
    ///
    /// Call it after [`Self::take_events`] in the same frame, which is where the launches and the
    /// switches are told.
    pub fn take_ui_cues(&mut self) -> Vec<UiCue> {
        let sheets = self.sheet_mask();
        if sheets != self.sheets_seen {
            self.sheets_seen = sheets;
            self.cues.push(UiCue::SheetThud);
        }
        self.cues.take()
    }

    /// The note under the question about saves that is up.
    pub fn saves_note(&self) -> String {
        self.ui.get_confirm_saves_detail().to_string()
    }

    /// The words of the question or sheet that is up, empty when none has any: what the player is
    /// asked, the removal's note, or where the games are kept on the add sheet.
    pub fn dialog_text(&self) -> String {
        let ui = &self.ui;
        if ui.get_duplicate_open() {
            self.texts.duplicate_message.clone()
        } else if ui.get_confirm_saves_open() {
            self.texts.confirm_saves_title.clone()
        } else if ui.get_post_extract_archive_open() {
            tr::dialogs_installed_delete_archive_question(&self.texts.post_extract_game)
        } else if ui.get_shared_ask_open() {
            ui.get_shared_ask_text().to_string()
        } else if ui.get_confirm_remove_open() {
            ui.get_confirm_item().remove_note.to_string()
        } else if ui.get_add_open() {
            ui.get_home().to_string()
        } else {
            String::new()
        }
    }

    /// The Back key: closes the sheet that is up, or asks to cancel the work that runs. False
    /// when the library shows alone, so that Back leaves the app.
    pub fn back(&mut self) -> bool {
        (!self.has_dialog() && self.leave_update()) || self.close_top()
    }

    /// Closes the menu, sheet or question that is on top. True when one was.
    fn close_top(&mut self) -> bool {
        if self.close_in_sheet() {
            self.fresh = true;
            return true;
        }
        let ui = &self.ui;
        let mut events = self.events.borrow_mut();
        if ui.get_loading() {
            // A start cannot be taken back: the key is taken and does nothing.
        } else if ui.get_menu_open() {
            ui.set_menu_open(false);
        } else if ui.get_duplicate_open() {
            ui.set_duplicate_open(false);
            events.push(LauncherUiEvent::DuplicateCancel);
        } else if ui.get_confirm_saves_open() {
            ui.set_confirm_saves_open(false);
            events.push(LauncherUiEvent::DeclineSavesImport);
        } else if ui.get_post_extract_archive_open() {
            ui.set_post_extract_archive_open(false);
            events.push(LauncherUiEvent::KeepArchive);
        } else if ui.get_shared_ask_open() {
            ui.set_shared_ask_open(false);
            events.push(LauncherUiEvent::SkipSharedFolder);
        } else if ui.get_export_open() {
            // The work that runs cannot be closed over: the key is taken and does nothing.
            if ui.get_export_state() != PackageState::Running.index() {
                ui.set_export_open(false);
            }
        } else if ui.get_drop_open() {
            ui.set_drop_open(false);
        } else if ui.get_edit_open() {
            ui.set_edit_open(false);
        } else if ui.get_confirm_remove_patch() >= 0 {
            ui.set_confirm_remove_patch(-1);
        } else if ui.get_confirm_remove_open() {
            ui.set_confirm_remove_open(false);
        } else if ui.get_add_open() {
            ui.set_add_open(false);
        } else if ui.get_options_open() {
            ui.set_options_open(false);
        } else if ui.get_action_open() {
            ui.set_action_open(false);
        } else if ui.get_is_importing() {
            // Browsing goes on while work runs; with nothing else up, Back asks to cancel it. Work
            // that cannot be cancelled takes the key and does nothing.
            if ui.get_import_cancellable() {
                events.push(LauncherUiEvent::CancelImport);
            }
        } else {
            return false;
        }
        self.fresh = true;
        true
    }

    /// Closes what is on top of the game sheet's content, then the sheet itself, when none of
    /// the questions that lie over a sheet is up. True when something was closed.
    fn close_in_sheet(&self) -> bool {
        let ui = &self.ui;
        let covered = ui.get_menu_open()
            || ui.get_duplicate_open()
            || ui.get_confirm_saves_open()
            || ui.get_post_extract_archive_open()
            || ui.get_shared_ask_open()
            || ui.get_export_open()
            || ui.get_drop_open()
            || ui.get_edit_open()
            || ui.get_confirm_remove_patch() >= 0
            || ui.get_confirm_remove_open();
        if covered {
            return false;
        }
        if ui.get_add_patch_open() && ui.get_patches_game() >= 0 {
            ui.set_add_patch_open(false);
        } else if ui.get_import_saves_open() && ui.get_saves_game() >= 0 {
            ui.set_import_saves_open(false);
        } else if ui.global::<SheetKeys<'_>>().get_menu_patch() >= 0 {
            ui.global::<SheetKeys<'_>>().set_menu_patch(-1);
        } else if ui.get_sheet_asked() >= 0 {
            ui.set_sheet_asked(-1);
        } else if ui.get_saves_game() >= 0 || ui.get_patches_game() >= 0 {
            ui.set_saves_game(-1);
            ui.set_patches_game(-1);
            ui.set_action_open(false);
        } else {
            return false;
        }
        true
    }

    /// What the player pressed since the last call.
    pub fn take_events(&mut self) -> Vec<LauncherUiEvent> {
        let mut events = std::mem::take(&mut *self.events.borrow_mut());
        self.cues.extend(events.iter().filter_map(cue_of));
        self.apply_search();
        // The details sheet coming up is one event, however long it stays.
        self.announce_sheet(&mut events);
        let editing = self.ui.get_edit_open();
        if editing && !self.details_announced {
            self.details_announced = true;
            events.extend(place(self.ui.get_action_item().id).map(LauncherUiEvent::OpenDetails));
        } else if !editing {
            self.details_announced = false;
        }
        events
    }

    // ----- text -----

    /// The text input of the search field, or of a field of the details sheet, has the focus: the
    /// soft keyboard should be up.
    pub fn wants_text_input(&self) -> bool {
        self.ui.get_text_focused()
    }

    /// Types `text` into the field that has the focus.
    pub fn type_text(&mut self, text: &str) {
        for c in text.chars() {
            self.press_key(&c.to_string());
        }
    }

    /// Deletes the character before the cursor of the field that has the focus.
    pub fn backspace(&mut self) {
        self.press_key("\u{8}");
    }

    pub(super) fn press_key(&mut self, text: &str) {
        let text = SharedString::from(text);
        self.window
            .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        self.window
            .dispatch_event(WindowEvent::KeyReleased { text });
        self.apply_search();
    }

    /// What the player typed in the search field.
    pub fn search_text(&self) -> String {
        self.ui.get_search_text().to_string()
    }

    /// Whether the filter shows the starred games only.
    pub fn favorites_only(&self) -> bool {
        self.ui.get_favorites_only()
    }

    // ----- exporting -----
}

/// The cue of something the player pressed, for the presses that have one of their own: a game
/// started is a chime, a patch or a favorite switched is a latch. A sheet opening is heard
/// through [`SlintLauncher::sheet_mask`], a card focused through the focus.
fn cue_of(event: &LauncherUiEvent) -> Option<UiCue> {
    match event {
        LauncherUiEvent::Launch(_) => Some(UiCue::LaunchChime),
        LauncherUiEvent::TogglePatch(_) | LauncherUiEvent::ToggleFavorite(_) => {
            Some(UiCue::ToggleLatch)
        }
        _ => None,
    }
}
