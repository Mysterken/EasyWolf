//! The read-only cards of the modal that the host fills in (About, Storage, update check, export
//! status): each setter leaves the modal alone when nothing it shows changed.

use wolf_host::update_check::UpdateStatus;

use super::{About, SlintOverlay, Storage};

impl SlintOverlay {
    /// Sets up the About section of the Display tab (`None` takes it away): the version it names
    /// and the buttons it offers.
    pub fn set_about(&mut self, about: Option<&About>) {
        let ui = &self.ui;
        let (shown, version, links, updates) = about
            .map_or((false, String::new(), false, false), |about| {
                (true, about.version.clone(), about.links, about.updates)
            });
        if ui.get_show_about() == shown
            && ui.get_app_version() == version.as_str()
            && ui.get_show_links() == links
            && ui.get_show_updates() == updates
        {
            return;
        }
        ui.set_show_about(shown);
        ui.set_app_version(version.into());
        ui.set_show_links(links);
        ui.set_show_updates(updates);
        self.fresh = true;
    }

    /// Sets up the Storage card of the System tab (`None` takes it away): the folder it names and
    /// whether the player chose it.
    pub fn set_storage(&mut self, storage: Option<&Storage>) {
        let ui = &self.ui;
        let (shown, folder, custom) = storage.map_or((false, String::new(), false), |storage| {
            (true, storage.folder.clone(), storage.custom)
        });
        if ui.get_show_storage() == shown
            && ui.get_games_folder() == folder.as_str()
            && ui.get_custom_games_folder() == custom
        {
            return;
        }
        ui.set_show_storage(shown);
        ui.set_games_folder(folder.into());
        ui.set_custom_games_folder(custom);
        self.fresh = true;
    }

    /// Tells the About section where the check for a newer release stands.
    pub fn set_update_status(&mut self, status: &UpdateStatus) {
        let (code, banner) = match status {
            UpdateStatus::Unknown => (0, String::new()),
            UpdateStatus::Checking => (1, String::new()),
            UpdateStatus::UpToDate => (2, String::new()),
            UpdateStatus::Available(release) => (3, release.banner()),
            UpdateStatus::Failed => (4, String::new()),
        };
        if self.ui.get_update_status() == code && self.ui.get_update_banner() == banner.as_str() {
            return;
        }
        self.ui.set_update_status(code);
        self.ui.set_update_banner(banner.into());
        self.fresh = true;
    }

    /// Which of the running game's panels the System tab offers to open.
    pub fn set_panel_rows(&mut self, save_anywhere: bool, messages: bool) {
        self.ui.set_show_save_anywhere(save_anywhere);
        self.ui.set_show_messages(messages);
        self.fresh = true;
    }

    /// Tells the Diagnostics card how the last export went (empty for the standing hint).
    pub fn set_export_status(&mut self, status: &str) {
        if self.ui.get_export_status() == status {
            return;
        }
        self.ui.set_export_status(status.into());
        self.fresh = true;
    }
}
