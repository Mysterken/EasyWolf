//! Getting a game from the system's file picker, which needs no storage permission: the player
//! picks a folder, or a `.zip`, `.7z`, `.rar` or `Data.wolf` file, and the app copies the game into its own
//! storage ([`crate::import`]).
//!
//! The picker is the platform's ([`Picker`]; on Android the Java activity, reached through JNI in
//! `jni_picker`). What it hands out is read through [`Documents`]: a folder is listed once and its
//! files are opened one by one; a `.zip` is opened once, as the one real file the picker gives, and
//! read by position ([`ZipSource`]); a `Data.wolf` is its own single entry. Each becomes a
//! [`GameSource`] for the importer, so this module and the importer run under `cargo test` with a
//! fake.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use std::sync::Mutex;

use crate::import::{GameSource, SourceEntry};
#[cfg(feature = "archive-rar")]
use crate::rar_source::RarSource;
#[cfg(feature = "archive-7z")]
use crate::sevenz_source::SevenZSource;
use crate::sideload::ArchiveKind;
use crate::zip_source::ZipSource;

/// What the player did in the picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickedKind {
    /// A folder was chosen.
    Folder,
    /// A `.zip`, `.7z`, `.rar` or `Data.wolf` file was chosen.
    File,
    /// A file that is neither was chosen.
    Rejected,
    /// The player backed out.
    Cancelled,
    /// The picker could not open.
    Error,
}

/// The picker's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picked {
    /// What was picked.
    pub kind: PickedKind,
    /// What names the folder or file to the platform.
    pub uri: String,
    /// The folder's or file's name, as the picker shows it; empty when unknown.
    pub name: String,
}

impl Picked {
    /// The answer as the Java side writes it: `kind TAB uri TAB name`.
    pub fn parse(line: &str) -> Option<Self> {
        let mut parts = line.splitn(3, '\t');
        let kind = match parts.next()? {
            "folder" => PickedKind::Folder,
            "file" => PickedKind::File,
            "rejected" => PickedKind::Rejected,
            "cancelled" => PickedKind::Cancelled,
            "error" => PickedKind::Error,
            _ => return None,
        };
        Some(Self {
            kind,
            uri: parts.next()?.to_owned(),
            name: parts.next().unwrap_or_default().to_owned(),
        })
    }
}

/// A file of a picked folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeEntry {
    /// `/` separated, relative to the folder.
    pub path: String,
    /// What opens the file below the folder.
    pub id: String,
    /// The file's size in bytes.
    pub size: u64,
}

/// The lines `relative path TAB document id TAB size` the Java side lists a folder with. A line
/// that does not parse is left out.
pub fn parse_tree_listing(text: &str) -> Vec<TreeEntry> {
    text.lines()
        .filter_map(|line| {
            let mut parts = line.splitn(3, '\t');
            let (path, id, size) = (parts.next()?, parts.next()?, parts.next()?);
            Some(TreeEntry {
                path: path.to_owned(),
                id: id.to_owned(),
                size: size.trim().parse().unwrap_or(0),
            })
        })
        .collect()
}

/// What the picker's documents are read with.
pub trait Documents: Sync {
    /// The listing of every file below the folder `tree_uri` ([`parse_tree_listing`]); the walk
    /// stops past [`crate::import::MAX_ENTRIES`].
    ///
    /// # Errors
    ///
    /// The folder cannot be read.
    fn list_tree(&self, tree_uri: &str) -> Result<String, String>;

    /// The file `id` below the folder `tree_uri`, opened for reading.
    ///
    /// # Errors
    ///
    /// The file cannot be opened.
    fn open_tree_document(&self, tree_uri: &str, id: &str) -> io::Result<File>;

    /// The picked file `uri`, opened for reading.
    ///
    /// # Errors
    ///
    /// The file cannot be opened.
    fn open_document(&self, uri: &str) -> io::Result<File>;
}

/// The file at `uri` opened for reading when `uri` is a file-system path (`/storage/...` or
/// `C:\...`), as the library names an archive the player put in a games folder by hand; `None`
/// for what the system's content resolver opens (`content://...`), which is not ours to open.
pub fn open_local_path(uri: &str) -> Option<io::Result<File>> {
    let path = Path::new(uri);
    (!uri.is_empty() && !uri.contains("://") && (uri.starts_with('/') || path.is_absolute()))
        .then(|| File::open(path))
}

/// A game as a home screen shortcut shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeShortcut {
    /// The library's name for the game: all the shortcut carries back.
    pub slug: String,
    /// The title the library shows.
    pub title: String,
    /// The game's picture: width, height and `0xAARRGGBB` pixels by rows. `None` shows the app's.
    pub picture: Option<(u32, u32, Vec<i32>)>,
}

/// The system's file picker, started from the render loop and polled from it.
pub trait Picker: Send + Sync {
    /// Opens the picker on a game folder.
    fn pick_folder(&self);

    /// Opens the picker on a game's `.zip`, `.7z`, `.rar` or `Data.wolf`.
    fn pick_file(&self);

    /// Opens the picker on a SoundFont, a `.sf2` file. The answer comes through
    /// [`Picker::take_picked`] like a game's: [`PickedKind::File`] for a `.sf2`, [`PickedKind::Rejected`]
    /// for any other file.
    fn pick_soundfont(&self);

    /// Opens the picker on an image for a game's icon: a `.png`, `.jpg` or `.ico`. The answer
    /// comes through [`Picker::take_picked`]: [`PickedKind::File`] for an image,
    /// [`PickedKind::Rejected`] for any other file. The default does nothing: a picker that cannot
    /// choose an image never answers.
    fn pick_image(&self) {}

    /// Whether the platform can open a link in the browser ([`Picker::open_url`]). The default
    /// says no, and the About section offers no repository button.
    fn can_open_url(&self) -> bool {
        false
    }

    /// Whether the platform can fetch the newest release ([`Picker::fetch_latest_release`]): it
    /// reaches the web, which a build that holds no network permission does not. The default says
    /// no, and the About section offers no check.
    fn can_fetch_release(&self) -> bool {
        false
    }

    /// Opens `url` in the system's browser. The caller has checked that it is a page of this
    /// project's repository.
    fn open_url(&self, _url: &str) {}

    /// Offers `text` to the player's choice of app (mail, a messenger, a notes app) through the
    /// system's share sheet, `subject` as its title. Returns whether the sheet was started. The
    /// default says no: a platform with no share sheet saves the text to a file instead.
    fn share_text(&self, _subject: &str, _text: &str) -> bool {
        false
    }

    /// The text GitHub answers to a request for the latest release
    /// ([`crate::update_check::LATEST_RELEASE_API`], sent with
    /// [`crate::update_check::USER_AGENT`]); `None` when there is no answer. Blocks until it
    /// comes or times out, so it is called from a thread of its own.
    fn fetch_latest_release(&self) -> Option<String> {
        None
    }

    /// Posts, or updates, the status-bar notification `id` of a background job: `title` and
    /// `status` as text, a progress bar at `progress` of `max` (indeterminate when `max` is 0 and
    /// the job is `ongoing`, none when it is not). A finished job posts with `ongoing` false: the
    /// player may dismiss it. The default does nothing, where there is no notification area.
    fn show_job_notification(
        &self,
        _id: u32,
        _title: &str,
        _status: &str,
        _progress: u32,
        _max: u32,
        _ongoing: bool,
    ) {
    }

    /// Takes the notification `id` away. The default does nothing.
    fn cancel_job_notification(&self, _id: u32) {}

    /// Keeps the processor awake while a job runs with the screen off; a safety time-out frees it
    /// should [`Picker::release_wake_lock`] never come. The default does nothing.
    fn acquire_wake_lock(&self) {}

    /// Lets the processor sleep again. The default does nothing.
    fn release_wake_lock(&self) {}

    /// Sets the orientations the app asks for, as `ActivityInfo.SCREEN_ORIENTATION_*` values:
    /// one while the phone's auto-rotate is off, one while it is on.
    fn set_orientation_rule(&self, _auto_rotate_off: i32, _auto_rotate_on: i32) {}
    /// Asks the player for the right to post notifications where the system makes it a runtime
    /// permission. A refusal changes nothing else. The default does nothing.
    fn ensure_notification_permission(&self) {}

    /// What the player chose, once; `None` while nothing new came.
    fn take_picked(&self) -> Option<Picked>;

    /// Whether the home screen takes a shortcut to a game.
    fn can_pin_shortcuts(&self) -> bool {
        false
    }

    /// Asks the system to put `shortcut` on the home screen; the system asks the player. `false`
    /// when it would not.
    fn pin_shortcut(&self, _shortcut: &HomeShortcut) -> bool {
        false
    }

    /// The slugs of the games that have a shortcut on the home screen.
    fn pinned_shortcuts(&self) -> Vec<String> {
        Vec::new()
    }

    /// Gives the shortcut of the game its title and picture of now, and lets it open again.
    fn refresh_shortcut(&self, _shortcut: &HomeShortcut) {}

    /// Turns off the shortcut of the game `slug`, which shows `message` when it is tapped.
    fn disable_shortcut(&self, _slug: &str, _message: &str) {}

    /// The game a shortcut asked for since the last call, as the intent said it: any app may
    /// have sent it.
    fn take_shortcut(&self) -> Option<String> {
        None
    }

    /// Asks the player whether to leave the game that runs for another, with the system's own
    /// dialog. The answer comes through [`Picker::take_switch_answer`].
    fn ask_switch_game(&self, _message: &str, _leave: &str, _stay: &str) {}

    /// The answer to [`Picker::ask_switch_game`], once; `true` to leave.
    fn take_switch_answer(&self) -> Option<bool> {
        None
    }

    /// Takes the question down, unanswered.
    fn dismiss_switch_question(&self) {}

    /// Shows `message` over whatever the app shows, for a few seconds.
    fn show_toast(&self, _message: &str) {}

    /// Opens the system's save-to dialog for a new `.zip` document, `suggested_name` to begin
    /// with. The answer comes through [`Picker::take_created`]. The default does nothing: a
    /// picker that cannot write documents never answers.
    fn create_zip(&self, _suggested_name: &str) {}

    /// The document the save-to dialog made, once: [`PickedKind::File`] with its `uri` and name,
    /// [`PickedKind::Cancelled`] when the player backed out (nothing was made), or
    /// [`PickedKind::Error`]; `None` while nothing new came.
    fn take_created(&self) -> Option<Picked> {
        None
    }

    /// The document `uri` made by the save-to dialog, opened for writing and emptied.
    ///
    /// # Errors
    ///
    /// The document cannot be opened for writing.
    fn open_output_document(&self, _uri: &str) -> io::Result<File> {
        Err(io::ErrorKind::Unsupported.into())
    }

    /// How far the device's time zone is from UTC at `unix` seconds, in seconds east; 0 where
    /// the platform cannot say.
    fn utc_offset_seconds(&self, _unix: i64) -> i32 {
        0
    }

    /// The files of what `picked` names, to copy. Nothing is read yet.
    ///
    /// # Errors
    ///
    /// `picked` names no game container; the message is for the player.
    fn open_source<'a>(&'a self, picked: &Picked) -> Result<Box<dyn GameSource + 'a>, String>;

    /// The bytes free for the app on the volume holding `dir`; `None` when the system does not
    /// say.
    fn free_bytes(&self, dir: &Path) -> Option<u64>;

    /// The external storage folder the system names (`/storage/emulated/0`), asked, never
    /// guessed; `None` when it says none.
    fn external_storage_path(&self) -> Option<String> {
        None
    }

    /// Opens the system's page where the player allows the app All files access. The answer is
    /// not returned: the app reads the permission again when it comes back to the foreground. The
    /// default does nothing.
    fn open_all_files_settings(&self) {}
}

/// The source for `picked`, read through `documents`: a folder is walked once when the importer
/// asks for the listing, a `.zip`, `.7z` or `.rar` is opened once and its entries are read from that
/// one file, any
/// other file is its own single entry.
///
/// # Errors
///
/// `picked` is neither a folder nor a file.
pub fn source_for<'a>(
    documents: &'a dyn Documents,
    picked: &Picked,
) -> Result<Box<dyn GameSource + 'a>, String> {
    match picked.kind {
        PickedKind::Folder => Ok(Box::new(TreeSource {
            documents,
            tree_uri: picked.uri.clone(),
            entries: Mutex::new(Vec::new()),
        })),
        PickedKind::File => match ArchiveKind::from_name(&picked.name) {
            Some(kind) => archive_source(documents, picked, kind),
            None => Ok(Box::new(FileSource {
                documents,
                uri: picked.uri.clone(),
                name: picked.name.clone(),
            })),
        },
        _ => Err("Nothing was picked.".to_owned()),
    }
}

/// The `.zip`, `.7z` or `.rar` file `picked` is, opened once; its entries are read from that one
/// file.
fn archive_source<'a>(
    documents: &'a dyn Documents,
    picked: &Picked,
    kind: ArchiveKind,
) -> Result<Box<dyn GameSource + 'a>, String> {
    let file = documents
        .open_document(&picked.uri)
        .map_err(|error| format!("{} could not be opened: {error}", picked.name))?;
    let unreadable = |error: String| format!("{} could not be read: {error}", picked.name);
    Ok(match kind {
        ArchiveKind::Zip => Box::new(ZipSource::from_file(file).map_err(unreadable)?),
        #[cfg(feature = "archive-7z")]
        ArchiveKind::SevenZ => Box::new(SevenZSource::from_file(file).map_err(unreadable)?),
        #[cfg(feature = "archive-rar")]
        ArchiveKind::Rar => Box::new(RarSource::from_file(file).map_err(unreadable)?),
        #[cfg(not(feature = "archive-7z"))]
        ArchiveKind::SevenZ => {
            return Err(format!(
                "{} is a .7z, which this build does not read.",
                picked.name
            ));
        }
        #[cfg(not(feature = "archive-rar"))]
        ArchiveKind::Rar => {
            return Err(format!(
                "{} is a .rar, which this build does not read.",
                picked.name
            ));
        }
    })
}

/// A picked folder.
struct TreeSource<'a> {
    documents: &'a dyn Documents,
    tree_uri: String,
    /// The listing, in the order the importer indexes it.
    entries: Mutex<Vec<TreeEntry>>,
}

impl GameSource for TreeSource<'_> {
    fn list(&self) -> Result<Vec<SourceEntry>, String> {
        let text = self.documents.list_tree(&self.tree_uri)?;
        let entries = parse_tree_listing(&text);
        let listing = entries
            .iter()
            .map(|entry| SourceEntry {
                path: entry.path.clone(),
                size: entry.size,
            })
            .collect();
        *self.entries.lock().unwrap_or_else(|e| e.into_inner()) = entries;
        Ok(listing)
    }

    fn open(&self, index: usize) -> io::Result<Box<dyn Read>> {
        let id = self
            .entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(index)
            .map(|entry| entry.id.clone())
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such entry"))?;
        Ok(Box::new(
            self.documents.open_tree_document(&self.tree_uri, &id)?,
        ))
    }
}

/// A picked `Data.wolf`.
struct FileSource<'a> {
    documents: &'a dyn Documents,
    uri: String,
    name: String,
}

impl GameSource for FileSource<'_> {
    fn list(&self) -> Result<Vec<SourceEntry>, String> {
        let file = self
            .documents
            .open_document(&self.uri)
            .map_err(|error| format!("{} could not be opened: {error}", self.name))?;
        let size = file.metadata().map_or(0, |meta| meta.len());
        Ok(vec![SourceEntry {
            path: self.name.clone(),
            size,
        }])
    }

    fn open(&self, index: usize) -> io::Result<Box<dyn Read>> {
        if index != 0 {
            return Err(io::Error::new(io::ErrorKind::NotFound, "no such entry"));
        }
        Ok(Box::new(self.documents.open_document(&self.uri)?))
    }
}

/// A picker for the tests: it answers with what it was given and reads in-memory files.
#[cfg(any(test, feature = "test-support"))]
pub mod fake {
    use super::*;
    use crate::import::test_support::MemorySource;
    use std::path::PathBuf;

    /// A scripted [`Picker`] for tests: answers with what was set up and records what it was asked.
    #[derive(Default)]
    pub struct FakePicker {
        /// What the next `pick_*` call is answered with.
        pub answer: Mutex<Option<Picked>>,
        /// What the player has been shown: `folder` or `file`, in order.
        pub shown: Mutex<Vec<&'static str>>,
        /// The suggested names the save-to dialog was shown with.
        pub created_names: Mutex<Vec<String>>,
        /// The picked answer, once picked.
        pub pending: Mutex<Option<Picked>>,
        /// The game's files.
        pub files: Vec<(String, Vec<u8>)>,
        /// The free space the device reports, in bytes; `None` when unknown.
        pub free: Option<u64>,
        /// While set, opening a file of the game, or the document itself, waits: an import that
        /// is held up.
        pub hold: std::sync::Arc<std::sync::atomic::AtomicBool>,
        /// A real file the picked document is, read through the picker's own routing
        /// ([`source_for`]) instead of `files`.
        pub document: Option<TempFile>,
        /// How many times a document was opened.
        pub opened: std::sync::atomic::AtomicUsize,
        /// What the next [`Picker::create_zip`] is answered with.
        pub create_answer: Mutex<Option<Picked>>,
        /// The answer of the save-to dialog, once shown.
        pub created: Mutex<Option<Picked>>,
        /// The file the created document is: where [`Picker::open_output_document`] writes.
        pub output: Mutex<Option<PathBuf>>,
        /// Opening the created document fails.
        pub output_fails: std::sync::atomic::AtomicBool,
        /// The time zone: seconds east of UTC.
        pub utc_offset: i32,
        /// How many times the system's All files access page was opened.
        pub settings_opened: std::sync::atomic::AtomicU32,
        /// The picker reaches the web.
        pub web: std::sync::atomic::AtomicBool,
        /// The picker opens links but cannot reach the web (a build with no network permission).
        pub links_only: std::sync::atomic::AtomicBool,
        /// What a request for the latest release is answered with.
        pub release: Mutex<Option<String>>,
        /// The links opened in the browser, in order.
        pub urls: Mutex<Vec<String>>,
        /// How many times the latest release was asked for.
        pub fetches: std::sync::atomic::AtomicU32,
        /// The external storage folder the system names.
        pub external: Option<String>,
        /// The job notifications posted, in order.
        pub notifications: Mutex<Vec<PostedNotification>>,
        /// The ids of the job notifications taken away, in order.
        pub cancelled_notifications: Mutex<Vec<u32>>,
        /// `acquire` and `release`, as the wake lock was asked for.
        pub wake_locks: Mutex<Vec<&'static str>>,
        /// Each orientation rule asked for: with auto-rotate off, and on.
        pub orientations: Mutex<Vec<(i32, i32)>>,
        /// How many times the notification permission was asked for.
        pub notification_permission_asks: std::sync::atomic::AtomicU32,
    }

    /// One call of [`Picker::show_job_notification`].
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct PostedNotification {
        /// The notification's id.
        pub id: u32,
        /// Its title.
        pub title: String,
        /// Its status line.
        pub status: String,
        /// The work done so far.
        pub progress: u32,
        /// The work in all; `progress` is out of this.
        pub max: u32,
        /// Whether the notification stays until the job ends.
        pub ongoing: bool,
    }

    /// A file in the temp folder, deleted on drop.
    pub struct TempFile(PathBuf);

    impl TempFile {
        /// Writes `bytes` to a new file in the temporary folder, which is removed with the value.
        pub fn with(bytes: &[u8]) -> Self {
            use std::sync::atomic::{AtomicU32, Ordering};
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let path = std::env::temp_dir().join(format!(
                "wolf-android-document-{}-{}.zip",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::write(&path, bytes).unwrap();
            Self(path)
        }
    }

    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    impl Documents for FakePicker {
        fn list_tree(&self, _: &str) -> Result<String, String> {
            Err("no folders here".to_owned())
        }

        fn open_tree_document(&self, _: &str, _: &str) -> io::Result<File> {
            Err(io::ErrorKind::NotFound.into())
        }

        fn open_document(&self, _: &str) -> io::Result<File> {
            self.opened
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            File::open(&self.document.as_ref().ok_or(io::ErrorKind::NotFound)?.0)
        }
    }

    impl FakePicker {
        /// A picker whose pick is the `.zip` archive `bytes`.
        pub fn answering_zip(answer: Picked, bytes: &[u8]) -> Self {
            Self {
                answer: Mutex::new(Some(answer)),
                document: Some(TempFile::with(bytes)),
                ..Self::default()
            }
        }

        /// Creates a picker that answers with `answer` and serves `files` as the game's files.
        pub fn answering(answer: Picked, files: Vec<(String, Vec<u8>)>) -> Self {
            Self {
                answer: Mutex::new(Some(answer)),
                files,
                ..Self::default()
            }
        }

        fn show(&self, what: &'static str) {
            self.shown.lock().unwrap().push(what);
            *self.pending.lock().unwrap() = self.answer.lock().unwrap().take();
        }
    }

    impl Picker for FakePicker {
        fn pick_folder(&self) {
            self.show("folder");
        }

        fn pick_file(&self) {
            self.show("file");
        }

        fn pick_soundfont(&self) {
            self.show("soundfont");
        }

        fn pick_image(&self) {
            self.show("image");
        }

        fn external_storage_path(&self) -> Option<String> {
            self.external.clone()
        }

        fn can_open_url(&self) -> bool {
            self.web.load(std::sync::atomic::Ordering::Relaxed)
        }

        fn can_fetch_release(&self) -> bool {
            self.can_open_url() && !self.links_only.load(std::sync::atomic::Ordering::Relaxed)
        }

        fn open_url(&self, url: &str) {
            self.urls.lock().unwrap().push(url.to_owned());
        }

        fn fetch_latest_release(&self) -> Option<String> {
            self.fetches
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.release.lock().unwrap().clone()
        }

        fn show_job_notification(
            &self,
            id: u32,
            title: &str,
            status: &str,
            progress: u32,
            max: u32,
            ongoing: bool,
        ) {
            self.notifications.lock().unwrap().push(PostedNotification {
                id,
                title: title.to_owned(),
                status: status.to_owned(),
                progress,
                max,
                ongoing,
            });
        }

        fn cancel_job_notification(&self, id: u32) {
            self.cancelled_notifications.lock().unwrap().push(id);
        }

        fn set_orientation_rule(&self, auto_rotate_off: i32, auto_rotate_on: i32) {
            self.orientations
                .lock()
                .unwrap()
                .push((auto_rotate_off, auto_rotate_on));
        }

        fn acquire_wake_lock(&self) {
            self.wake_locks.lock().unwrap().push("acquire");
        }

        fn release_wake_lock(&self) {
            self.wake_locks.lock().unwrap().push("release");
        }

        fn ensure_notification_permission(&self) {
            self.notification_permission_asks
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }

        fn take_picked(&self) -> Option<Picked> {
            self.pending.lock().unwrap().take()
        }

        fn create_zip(&self, suggested_name: &str) {
            self.created_names
                .lock()
                .unwrap()
                .push(suggested_name.to_owned());
            self.shown.lock().unwrap().push("create");
            *self.created.lock().unwrap() = self.create_answer.lock().unwrap().take();
        }

        fn take_created(&self) -> Option<Picked> {
            self.created.lock().unwrap().take()
        }

        fn open_output_document(&self, _: &str) -> io::Result<File> {
            if self.output_fails.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(io::Error::other("the document would not open"));
            }
            let path = self
                .output
                .lock()
                .unwrap()
                .clone()
                .ok_or(io::ErrorKind::NotFound)?;
            File::create(path)
        }

        fn utc_offset_seconds(&self, _: i64) -> i32 {
            self.utc_offset
        }

        fn open_source<'a>(&'a self, picked: &Picked) -> Result<Box<dyn GameSource + 'a>, String> {
            let hold = self.hold.clone();
            let wait = move || {
                while hold.load(std::sync::atomic::Ordering::Relaxed) {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
            };
            if self.document.is_some() {
                wait();
                return source_for(self, picked);
            }
            let files: Vec<(&str, &[u8])> = self
                .files
                .iter()
                .map(|(path, bytes)| (path.as_str(), bytes.as_slice()))
                .collect();
            let mut source = MemorySource::new(&files);
            source.on_open = Some(Box::new(move |_| wait()));
            Ok(Box::new(source))
        }

        fn free_bytes(&self, _: &Path) -> Option<u64> {
            self.free
        }

        fn open_all_files_settings(&self) {
            self.settings_opened
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    #[test]
    fn the_pickers_answer_is_read() {
        assert_eq!(
            Picked::parse("folder\tcontent://tree/abc\tMy Game"),
            Some(Picked {
                kind: PickedKind::Folder,
                uri: "content://tree/abc".into(),
                name: "My Game".into(),
            })
        );
        assert_eq!(
            Picked::parse("file\tcontent://doc/1\tData.wolf").map(|p| p.kind),
            Some(PickedKind::File)
        );
        for (word, kind) in [
            ("rejected", PickedKind::Rejected),
            ("cancelled", PickedKind::Cancelled),
            ("error", PickedKind::Error),
        ] {
            assert_eq!(
                Picked::parse(&format!("{word}\t\t")).map(|p| p.kind),
                Some(kind)
            );
        }
        // A name is optional; a word nobody knows is no answer.
        assert_eq!(Picked::parse("folder\tx").unwrap().name, "");
        assert_eq!(Picked::parse("sideways\tx\ty"), None);
        assert_eq!(Picked::parse("folder"), None);
    }

    #[test]
    fn a_file_system_path_is_opened_directly_and_a_content_uri_is_left_to_the_system() {
        let path =
            std::env::temp_dir().join(format!("wolf-picker-local-{}.7z", std::process::id()));
        std::fs::write(&path, b"archive").unwrap();
        let mut opened = open_local_path(path.to_str().unwrap())
            .expect("a path is opened here")
            .unwrap();
        let mut text = String::new();
        io::Read::read_to_string(&mut opened, &mut text).unwrap();
        assert_eq!(text, "archive");
        std::fs::remove_file(&path).unwrap();
        assert!(open_local_path(path.to_str().unwrap()).unwrap().is_err());
        assert!(open_local_path("content://doc/1").is_none());
        assert!(open_local_path("file:///x").is_none());
        assert!(open_local_path("").is_none());
    }

    #[test]
    fn a_folder_listing_gives_paths_ids_and_sizes() {
        let text = "Game/Data/BasicData/Game.dat\tprimary:Game/1\t120\nGame/readme.txt\tprimary:Game/2\t0\n";
        assert_eq!(
            parse_tree_listing(text),
            vec![
                TreeEntry {
                    path: "Game/Data/BasicData/Game.dat".into(),
                    id: "primary:Game/1".into(),
                    size: 120,
                },
                TreeEntry {
                    path: "Game/readme.txt".into(),
                    id: "primary:Game/2".into(),
                    size: 0,
                },
            ]
        );
        // A broken line and a size that is no number are survived.
        assert_eq!(parse_tree_listing("no tabs\nA\tid\tmany\n").len(), 1);
        assert_eq!(parse_tree_listing("A\tid\tmany\n")[0].size, 0);
        assert!(parse_tree_listing("").is_empty());
    }

    /// Documents that are files in a temp folder: the id of a tree file is its path below it.
    struct DiskDocuments {
        root: PathBuf,
        listing: String,
    }

    impl Documents for DiskDocuments {
        fn list_tree(&self, _: &str) -> Result<String, String> {
            Ok(self.listing.clone())
        }

        fn open_tree_document(&self, _: &str, id: &str) -> io::Result<File> {
            File::open(self.root.join(id))
        }

        fn open_document(&self, uri: &str) -> io::Result<File> {
            File::open(self.root.join(uri))
        }
    }

    fn temp_root() -> PathBuf {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "wolf-android-picker-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_picked_folder_is_listed_once_and_its_files_open_by_index() {
        let root = temp_root();
        std::fs::write(root.join("a"), b"first").unwrap();
        std::fs::write(root.join("b"), b"second").unwrap();
        let documents = DiskDocuments {
            root: root.clone(),
            listing: "Pick/x.txt\ta\t5\nPick/y.txt\tb\t6\n".into(),
        };
        let picked = Picked {
            kind: PickedKind::Folder,
            uri: "tree".into(),
            name: "Pick".into(),
        };
        let source = source_for(&documents, &picked).unwrap();
        // Nothing opens before the listing.
        assert!(source.open(0).is_err());
        let entries = source.list().unwrap();
        assert_eq!(
            entries,
            vec![
                SourceEntry {
                    path: "Pick/x.txt".into(),
                    size: 5
                },
                SourceEntry {
                    path: "Pick/y.txt".into(),
                    size: 6
                },
            ]
        );
        let mut text = String::new();
        source.open(1).unwrap().read_to_string(&mut text).unwrap();
        assert_eq!(text, "second");
        assert!(source.open(2).is_err());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_picked_file_is_one_entry_with_its_size() {
        let root = temp_root();
        std::fs::write(root.join("doc"), b"archive").unwrap();
        let documents = DiskDocuments {
            root: root.clone(),
            listing: String::new(),
        };
        let picked = Picked {
            kind: PickedKind::File,
            uri: "doc".into(),
            name: "Data.wolf".into(),
        };
        let source = source_for(&documents, &picked).unwrap();
        assert_eq!(
            source.list().unwrap(),
            vec![SourceEntry {
                path: "Data.wolf".into(),
                size: 7
            }]
        );
        let mut text = String::new();
        source.open(0).unwrap().read_to_string(&mut text).unwrap();
        assert_eq!(text, "archive");
        assert!(source.open(1).is_err());
        let missing = Picked {
            uri: "gone".into(),
            ..picked
        };
        assert!(source_for(&documents, &missing).unwrap().list().is_err());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_cancelled_pick_has_no_source() {
        let documents = DiskDocuments {
            root: PathBuf::new(),
            listing: String::new(),
        };
        let picked = Picked::parse("cancelled\t\t").unwrap();
        assert!(source_for(&documents, &picked).is_err());
    }

    #[test]
    fn a_picked_zip_is_listed_from_its_one_opened_file_and_a_data_wolf_stays_one_entry() {
        use crate::picker::fake::FakePicker;
        use crate::sideload::test_support::zip;

        let archive = zip(&[
            (b"Game/", b"", false),
            (b"Game/Data/BasicData/Game.dat", b"dat", true),
            (b"Game/Data/a.mps", b"map", false),
        ]);
        let picker =
            FakePicker::answering_zip(Picked::parse("file\tdoc\tGame.ZIP").unwrap(), &archive);
        let source = source_for(&picker, &Picked::parse("file\tdoc\tGame.ZIP").unwrap()).unwrap();
        let listing = source.list().unwrap();
        assert_eq!(
            listing,
            vec![
                SourceEntry {
                    path: "Game/Data/BasicData/Game.dat".into(),
                    size: 3
                },
                SourceEntry {
                    path: "Game/Data/a.mps".into(),
                    size: 3
                },
            ]
        );
        let mut content = Vec::new();
        source.open(1).unwrap().read_to_end(&mut content).unwrap();
        source.open(0).unwrap().read_to_end(&mut content).unwrap();
        assert_eq!(content, b"mapdat");
        assert_eq!(
            picker.opened.load(Ordering::Relaxed),
            1,
            "one open for the listing and every entry"
        );

        // Any other file is its own single entry, opened for each read.
        let wolf = Picked::parse("file\tdoc\tData.wolf").unwrap();
        let picker = FakePicker::answering_zip(wolf.clone(), b"archive bytes");
        let source = source_for(&picker, &wolf).unwrap();
        assert_eq!(
            source.list().unwrap(),
            vec![SourceEntry {
                path: "Data.wolf".into(),
                size: 13
            }]
        );
    }

    #[test]
    fn a_picked_7z_or_rar_is_listed_from_its_one_opened_file() {
        use crate::archive_fixtures::{rar5, sevenz};
        use crate::picker::fake::FakePicker;

        let files = [
            ("Game/Data/BasicData/Game.dat", b"dat".to_vec()),
            ("Game/Data/a.mps", b"map".to_vec()),
        ];
        for (name, archive) in [
            ("Game.7z", sevenz(&files, true)),
            ("Game.RAR", rar5(&files, true)),
        ] {
            let picked = Picked::parse(&format!("file\tdoc\t{name}")).unwrap();
            let picker = FakePicker::answering_zip(picked.clone(), &archive);
            let source = source_for(&picker, &picked).unwrap();
            let listing = source.list().unwrap();
            assert_eq!(
                listing,
                vec![
                    SourceEntry {
                        path: "Game/Data/BasicData/Game.dat".into(),
                        size: 3
                    },
                    SourceEntry {
                        path: "Game/Data/a.mps".into(),
                        size: 3
                    },
                ],
                "{name}"
            );
            let mut content = Vec::new();
            source.open(1).unwrap().read_to_end(&mut content).unwrap();
            source.open(0).unwrap().read_to_end(&mut content).unwrap();
            assert_eq!(content, b"mapdat", "{name}");
            assert_eq!(picker.opened.load(Ordering::Relaxed), 1, "{name}");
        }
    }

    #[test]
    fn a_picked_7z_or_rar_that_is_no_archive_says_so() {
        use crate::picker::fake::FakePicker;
        for name in ["broken.7z", "broken.rar"] {
            let picked = Picked::parse(&format!("file\tdoc\t{name}")).unwrap();
            let picker = FakePicker::answering_zip(picked.clone(), b"not an archive at all");
            let why = source_for(&picker, &picked).err().unwrap();
            assert!(
                why.starts_with(&format!("{name} could not be read")),
                "{why}"
            );
        }
    }

    #[test]
    fn a_picked_zip_that_is_no_archive_says_so() {
        use crate::picker::fake::FakePicker;
        let zip = Picked::parse("file\tdoc\tbroken.zip").unwrap();
        let picker = FakePicker::answering_zip(zip.clone(), b"not an archive at all");
        let why = source_for(&picker, &zip).err().unwrap();
        assert!(why.starts_with("broken.zip could not be read"), "{why}");
    }
}
