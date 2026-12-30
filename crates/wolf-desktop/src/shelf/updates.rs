//! The look for a newer release on the shelf: when the library opens (at most once a day, unless
//! the player turned it off) and when the button of the settings is pressed. It runs beside the
//! window, and the answer only ever chooses which of the project's own release pages is named.

use std::path::Path;
use std::sync::Arc;

use wolf_host::update_check::{
    APP_VERSION, LATEST_RELEASE_API, MAX_ANSWER_BYTES, Release, TIMEOUT, USER_AGENT, UpdateStatus,
    is_project_link, known_release, line_release,
};
use wolf_host_ui::About;

use super::Shelf;
use crate::templates::{Fetch, Http};

/// What gets the text of GitHub's answer.
type FetchAnswer = Arc<dyn Fn() -> Option<String> + Send + Sync>;
/// What opens a page.
type OpenPage = Box<dyn Fn(&str) -> Result<(), String>>;

/// How the shelf reaches the project's releases.
pub struct Releases {
    /// The text of GitHub's answer about the newest release, or nothing. Blocks, so it runs on a
    /// thread of its own.
    pub fetch: FetchAnswer,
    /// Opens a page in the browser.
    pub open: OpenPage,
}

impl Releases {
    /// GitHub over HTTPS and the system's browser. The request names the program and nothing
    /// about the player.
    pub fn system() -> Self {
        Self {
            fetch: Arc::new(|| {
                Http::bounded(TIMEOUT, USER_AGENT)
                    .get(LATEST_RELEASE_API, MAX_ANSWER_BYTES as u64)
                    .map_err(|error| log::info!("no look for a newer release: {error}"))
                    .ok()
                    .and_then(|body| String::from_utf8(body).ok())
            }),
            open: Box::new(|url| crate::pack::open_folder(Path::new(url))),
        }
    }
}

impl Shelf {
    /// The shelf that looks for releases through `releases`: the About section offers the check,
    /// and a version learned before is named at once.
    #[must_use]
    pub fn with_releases(mut self, releases: Releases) -> Self {
        self.releases = Some(releases);
        self.session.set_about(Some(About {
            version: APP_VERSION.to_owned(),
            links: true,
            updates: true,
        }));
        let kept = self.store.load();
        if kept.auto_check_updates
            && let Some(release) = known_release(&kept.known_update_tag, APP_VERSION)
        {
            self.session
                .set_update_status(UpdateStatus::Available(release));
        }
        self.sync_update_line();
        self
    }

    /// The look the shelf makes when it opens, at the Unix time `now` in seconds: only with the
    /// switch on, and at most once a day.
    pub fn auto_check_updates(&mut self, now: u64) {
        let mut kept = self.store.load();
        if self.releases.is_none() || !kept.update_check_due(now) {
            return;
        }
        // Written first: a check that fails still counts, or an offline computer would ask at
        // every start.
        kept.last_update_check_epoch = now;
        self.store.save(&kept);
        self.start_update_check(false);
    }

    fn start_update_check(&mut self, asked: bool) {
        let Some(releases) = &self.releases else {
            return;
        };
        let fetch = Arc::clone(&releases.fetch);
        if self
            .updates
            .start(asked, self.session.update_status(), move || fetch())
        {
            self.session.set_update_status(UpdateStatus::Checking);
        }
    }

    /// Takes the answer of the check when it has come. True when the window must be drawn again.
    pub fn poll_updates(&mut self) -> bool {
        let Some(finished) = self.updates.poll(APP_VERSION) else {
            return false;
        };
        self.session.set_update_status(finished.status);
        if let Some(tag) = finished.learned {
            let mut kept = self.store.load();
            kept.known_update_tag = tag;
            self.store.save(&kept);
        }
        self.sync_update_line();
        true
    }

    /// Does what the settings asked of the releases: a check, a page of the project.
    pub(super) fn serve_update_requests(&mut self) {
        if let Some(url) = self.session.take_open_url() {
            self.open_page(&url);
        }
        if self.session.take_update_check() {
            self.start_update_check(true);
        }
    }

    fn open_page(&mut self, url: &str) {
        let Some(releases) = &self.releases else {
            return;
        };
        if !is_project_link(url) {
            log::warn!("a link was not opened: {url}");
        } else if let Err(error) = (releases.open)(url) {
            self.screen.set_message(Some(&error), false);
        }
    }

    fn update_shown(&self) -> Option<Release> {
        self.releases.as_ref()?;
        line_release(
            self.session.update_status(),
            &self.store.load(),
            APP_VERSION,
        )
    }

    fn sync_update_line(&mut self) {
        let release = self.update_shown();
        self.screen.set_update(release.as_ref());
    }

    pub(super) fn view_update(&mut self) {
        if let Some(release) = self.update_shown() {
            self.open_page(&release.url());
        }
    }

    pub(super) fn dismiss_update(&mut self) {
        if let Some(release) = self.update_shown() {
            let mut kept = self.store.load();
            kept.dismissed_update_tag = release.tag;
            self.store.save(&kept);
        }
        self.sync_update_line();
    }

    /// Writes the player's settings, keeping what the checks wrote since the modal read them.
    pub(super) fn store_settings(&mut self) {
        let mut settings = self.session.settings().clone();
        settings.keep_update_state_from(&self.store.load());
        self.store.save(&settings);
        self.sync_update_line();
    }
}
