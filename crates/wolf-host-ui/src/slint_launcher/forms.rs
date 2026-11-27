//! The package and details forms, the drop offer and the empty-library note.

use super::*;

impl SlintLauncher {
    /// Tells whether this front end packages games: the game sheet then offers "Export /
    /// Package...".
    pub fn set_package_available(&mut self, available: bool) {
        self.ui.set_package_available(available);
    }

    /// Opens the export sheet for game `game` with its `title`, a line about what it holds
    /// (`summary`), its `icon` (the bytes of an image) and the folder the builds go to. What the
    /// player chose of the platforms stays from the last time.
    pub fn show_package(
        &mut self,
        game: usize,
        title: &str,
        summary: &str,
        icon: Option<&[u8]>,
        out_dir: &str,
    ) {
        self.package_opened_title = title.to_owned();
        let ui = &self.ui;
        ui.set_export_game(index(game));
        ui.set_export_title(SharedString::from(title));
        ui.set_export_summary(SharedString::from(summary));
        match icon.and_then(icon_image) {
            Some(image) => {
                ui.set_export_icon(image);
                ui.set_export_has_icon(true);
            }
            None => ui.set_export_has_icon(false),
        }
        ui.set_export_out(SharedString::from(out_dir));
        ui.set_export_status(SharedString::default());
        ui.set_export_state(PackageState::Idle.index());
        ui.set_drop_open(false);
        ui.set_action_open(false);
        ui.set_export_open(true);
        self.fresh = true;
    }

    /// Switches the platforms of the export sheet on or off (`--targets` of the command line).
    pub fn set_package_targets(
        &mut self,
        windows: bool,
        linux: bool,
        macos: bool,
        android: bool,
        web: bool,
    ) {
        let ui = &self.ui;
        ui.set_export_windows(windows);
        ui.set_export_linux(linux);
        ui.set_export_macos(macos);
        ui.set_export_android(android);
        ui.set_export_web(web);
    }

    /// What the export sheet holds now.
    pub fn package_form(&self) -> PackageForm {
        let ui = &self.ui;
        PackageForm {
            game: place(ui.get_export_game()).unwrap_or(0),
            title: ui.get_export_title().to_string(),
            opened_title: self.package_opened_title.clone(),
            windows: ui.get_export_windows(),
            linux: ui.get_export_linux(),
            macos: ui.get_export_macos(),
            android: ui.get_export_android(),
            web: ui.get_export_web(),
            out_dir: ui.get_export_out().to_string(),
            android_key: ui.get_export_key().to_string(),
        }
    }

    /// Says how the export work stands: `status` fills the banner of the sheet.
    pub fn set_package_status(&mut self, status: &str, state: PackageState) {
        self.ui.set_export_status(SharedString::from(status));
        self.ui.set_export_state(state.index());
    }

    /// How the export work stands, and what the banner says of it.
    pub fn package_status(&self) -> (PackageState, String) {
        let state = match self.ui.get_export_state() {
            1 => PackageState::Running,
            2 => PackageState::Done,
            3 => PackageState::Failed,
            _ => PackageState::Idle,
        };
        (state, self.ui.get_export_status().to_string())
    }

    /// Whether the export sheet is up.
    pub fn package_is_open(&self) -> bool {
        self.ui.get_export_open()
    }

    /// Offers to play or package game `game`, which was just dropped onto the window, saying
    /// `text` of it.
    pub fn show_drop_offer(&mut self, game: usize, text: &str) {
        self.ui.set_drop_game(index(game));
        self.ui.set_drop_title(SharedString::from(text));
        self.ui.set_drop_open(true);
        self.fresh = true;
    }

    /// What the details sheet holds now: the typed title and version, and what to do to the icon.
    /// Still the sheet's after "Save Changes" has closed it, until the sheet opens again.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn details_form(&self) -> DetailsForm {
        let icon = match self.ui.get_edit_icon_state() {
            1 => self
                .details_icon
                .clone()
                .map_or(IconEdit::Keep, IconEdit::Replace),
            2 => IconEdit::Reset,
            _ => IconEdit::Keep,
        };
        DetailsForm {
            title: self.ui.get_edit_title().to_string(),
            version: self.ui.get_edit_version().to_string(),
            icon,
        }
    }

    /// Shows `bytes`, an image the player picked, as the icon the details sheet will save. False
    /// (and nothing changes) when they are no image the library can show.
    pub fn set_details_icon(&mut self, bytes: Vec<u8>) -> bool {
        let Some(image) = icon_image(&bytes) else {
            return false;
        };
        self.ui.set_edit_icon(image);
        self.ui.set_edit_icon_state(1);
        self.details_icon = Some(bytes);
        self.fresh = true;
        true
    }

    /// What the list says when it has no card to show.
    #[cfg(test)]
    pub(super) fn empty_note(&self) -> String {
        self.ui.get_empty_note().to_string()
    }

    /// The text of the game sheet's favorite row ("Favorite" or "Unfavorite").
    #[cfg(test)]
    pub(super) fn favorite_row_text(&self) -> String {
        self.ui.get_favorite_row_text().to_string()
    }
}
