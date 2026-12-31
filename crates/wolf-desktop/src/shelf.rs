//! The console shelf: what the desktop player shows when it is started with no game to play (no
//! command line game, no `EASYWOLF_DATA_DIR`, no `Data` folder or `Data.wolf` to be found). It is
//! the launcher of the other front ends ([`SlintLauncher`]) over a [`DiskLibrary`] of the games in
//! the `Games` folder beside the executable, or in the player's data folder when there is none.
//! Choosing a game ends the shelf and the player boots it as if its path had been the argument.
//!
//! The gear of the top bar and `F2` open the system settings over the shelf: the modal the game has
//! (the player's settings, the Diagnostics card with "Export Logs", the About section with the
//! credits), kept in the file the games read, so what is changed here holds when one starts.
//!
//! A game's sheet offers "Export / Package...", and a game folder dropped onto the window is offered
//! "Play Game" or "Package for Platforms...": both open the export sheet, whose work (the builds
//! of [`crate::pack`]) runs on a worker thread while the shelf stays alive. Its distribution
//! profile is the builds' `easywolf.toml` ([`crate::export_profile`]): read from the game's own
//! when the sheet opens, saved back into the game's folder on "Save easywolf.toml", and handed to
//! the builds as it stands when "Package" is pressed.

use std::ffi::OsString;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use wolf_text::tr;

use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, KeyCode, NamedKey, PhysicalKey};
use winit::platform::run_on_demand::EventLoopExtRunOnDemand;
use winit::window::{Window, WindowId};
use wolf_host::library::{DiskLibrary, GameLibrary, LibraryPaths, SilentPlatform};
use wolf_host::patches::PatchStore;
use wolf_host::preferences::SettingsStore;
use wolf_host::saves::folder_summary;
use wolf_host::scaler::{from_surface_pixel, to_surface_pixel};
use wolf_host::sideload::GameDescriptor;
use wolf_host::update_check::UpdateCheck;
use wolf_host::{ArchiveNames, ContainerRegistry, composite_onto};
use wolf_host_ui::{
    About, InputHintMode, LauncherUiEvent, PointerPhase, SettingsContext, SettingsSession,
    SlintLauncher,
};
use wolf_render::overlay::HudStats;

use wolf_host_ui::{PackageForm, PackageState};

use crate::export_profile::{ProfileSheet, check_profile, with_preset};
use crate::launch::{self, Source as GameSource};
use crate::library_window::{self, PREFERRED};
use crate::options::PackCommand;
use crate::pack::{self, PackRequest, Target, Update};
use crate::ready::Waiting;
use crate::settings_keys::{is_toggle_key, nav_key, repeats};
use crate::templates::{self, Source};
use crate::ui_feedback::UiFeedback;
use crate::window_scale::keep_size_across_scale_change;

mod actions;
mod folders;
mod managers;
mod memory;
mod play;
mod updates;

pub use updates::Releases;

pub use actions::{FilePicker, PickKind};
pub use play::Play;

use folders::{ShelfFolders, can_save_into, game_folder_of, save_folder_of};
use memory::{Memory, Spot};

/// How many pixels one line of a mouse wheel scrolls.
const WHEEL_LINE_PIXELS: f32 = 56.0;

/// The keys of the search, as the keyboard of this computer names them.
fn search_key() -> &'static str {
    if cfg!(target_os = "macos") {
        "Cmd+F"
    } else {
        "Ctrl+F"
    }
}

/// How often the shelf looks at timers (a long press) and animations (a flick) while it waits.
const TICK: Duration = Duration::from_millis(33);
/// The pause between two looks while a loading screen is up.
const FRAME: Duration = Duration::from_millis(16);

/// Where the games of the shelf are kept: `Games` beside the executable when that folder is
/// there, else `Games` in `data_home` (`~/.local/share/easywolf` and its kin), else beside the
/// executable all the same.
pub fn library_root(exe_dir: Option<&Path>, data_home: Option<&Path>) -> Option<PathBuf> {
    if let Some(dir) = exe_dir
        && dir.join(wolf_host::library::GAMES_DIR).is_dir()
    {
        return Some(dir.to_path_buf());
    }
    data_home
        .map(|home| home.join("easywolf"))
        .or_else(|| exe_dir.map(Path::to_path_buf))
}

/// The library of the shelf: the games below `root`, with the saves, details and settings the
/// other front ends keep kept below it too.
pub fn disk_library(root: PathBuf, registry: Rc<ContainerRegistry>) -> DiskLibrary {
    let patches = PatchStore::new(LibraryPaths::in_root(&root).patches_dir);
    DiskLibrary {
        location: Box::new(ShelfFolders::new(&root)),
        key_file: None,
        legacy: None,
        paths: Some(LibraryPaths::in_root(&root)),
        // The shelf only lists, removes and names games: the player boots the chosen one itself.
        with_audio: false,
        registry,
        platform: Rc::new(SilentPlatform),
        patches: Some(patches),
    }
}

/// How many saves `game` has where the player keeps them when it runs it. Only reads.
fn saves_of(game: &GameDescriptor, names: ArchiveNames<'_>, data_home: Option<&Path>) -> u32 {
    save_folder_of(game, names, data_home).map_or(0, |folder| {
        u32::try_from(folder_summary(&folder).files).unwrap_or(u32::MAX)
    })
}

/// What "Export Logs" does: writes the log and says where it went, or why it could not.
type LogExporter = Box<dyn FnMut() -> String>;

/// What the shelf knows, apart from the window.
pub struct Shelf {
    /// How releases are looked up and their pages opened; `None` asks nothing.
    releases: Option<Releases>,
    /// The check under way.
    updates: UpdateCheck,
    library: DiskLibrary,
    games: Vec<GameDescriptor>,
    screen: SlintLauncher,
    /// The player's settings and the modal that edits them (the system settings: no game is
    /// running).
    session: SettingsSession,
    /// Where the settings are kept: the file the games read.
    store: SettingsStore,
    /// The left button went down on the modal and has not come up: moves drag its sliders.
    modal_held: bool,
    export_logs: LogExporter,
    /// What `--pack` gave: the platforms, the folder and the templates the export sheet starts from.
    pack_defaults: PackCommand,
    /// The game folder an export is for when it is not one of the shelf's (`--pack GAME`).
    pack_path: Option<PathBuf>,
    /// The packaging run in progress.
    pack_job: Option<pack::Job>,
    /// Where the last export put its builds.
    pack_out: Option<PathBuf>,
    /// The distribution profile of the game the export sheet is open for.
    profile: ProfileSheet,
    /// What the cues of the launcher and the modal are heard and felt as; silent until
    /// [`Self::with_feedback`].
    feedback: UiFeedback,
    /// What opens the file dialogs.
    picker: FilePicker,
    /// The dialog and the copies that run beside the window.
    work: actions::Work,
    /// The game whose own settings the modal shows.
    game_scope: Option<actions::GameScope>,
    /// The game chosen, until it is started.
    chosen: Option<Play>,
    /// How the library shows and where its window was.
    memory: Memory,
    /// The game that was warned about a folder it cannot save into: pressing Play again runs it.
    warned: Option<PathBuf>,
}

impl Shelf {
    /// The shelf of `library`, with the settings kept in `store`.
    pub fn new(library: DiskLibrary, store: SettingsStore) -> Self {
        library.location.prepare();
        let mut screen = SlintLauncher::new();
        screen.set_desktop(search_key());
        screen.set_saves_available(true);
        screen.set_patches_available(true);
        screen.set_pixel_scale(1.0);
        let font = wolf_host::FontLibrary::system_ui_font();
        screen.set_font(font.clone());
        let mut session = SettingsSession::new(store.load());
        // A keyboard is behind the window: the header of the modal hints at its Back key.
        session.set_show_key_hints(true);
        session.set_font(font);
        // The About section and its credits; the desktop opens no links and checks for no
        // release, so the buttons of those are not offered.
        session.set_about(Some(About {
            version: wolf_host::update_check::APP_VERSION.to_owned(),
            links: false,
            updates: false,
        }));
        let mut shelf = Self {
            releases: None,
            updates: UpdateCheck::default(),
            library,
            games: Vec::new(),
            screen,
            session,
            store,
            modal_held: false,
            export_logs: Box::new(|| crate::diagnostics::export_logs(None)),
            pack_defaults: PackCommand::default(),
            pack_path: None,
            pack_job: None,
            pack_out: None,
            profile: ProfileSheet::default(),
            feedback: UiFeedback::silent(),
            picker: actions::no_picker(),
            work: actions::Work::default(),
            game_scope: None,
            chosen: None,
            memory: Memory::default(),
            warned: None,
        };
        shelf.screen.set_package_available(true);
        shelf.refresh();
        if let Some(root) = shelf.library_root() {
            shelf.memory = Memory::load(&root);
            shelf.memory.show_on(&mut shelf.screen);
        }
        shelf
    }

    /// The shelf whose cues (a focus step, a switch, a sheet, a launch) are heard and felt as
    /// `feedback` makes them.
    #[must_use]
    pub fn with_feedback(mut self, feedback: UiFeedback) -> Self {
        self.feedback = feedback;
        self
    }

    /// Plays the cues the launcher and the modal raised since the last call, under the settings the
    /// modal edits ([`UiFeedback::play`]). Called after the events are answered, which is where
    /// the launcher tells its launches and switches, and after a frame is composed, which is where
    /// the modal opens and closes.
    fn feel_cues(&mut self) {
        let mut cues = self.screen.take_ui_cues();
        cues.extend(self.session.take_ui_cues());
        self.feedback.play(&cues, self.session.settings());
    }

    /// The shelf of `--pack`: its flags are what the export sheet starts from, and the game it
    /// names (when it names one) is the sheet's game.
    pub fn with_pack(mut self, command: PackCommand) -> Self {
        self.pack_defaults = command;
        if let Some(path) = self.pack_defaults.game.clone() {
            self.open_package_path(path);
        }
        if let Some(targets) = self.pack_defaults.targets.clone() {
            self.screen.set_package_targets(
                targets.contains(&Target::Windows),
                targets.contains(&Target::Linux),
                targets.contains(&Target::MacOs),
                targets.contains(&Target::Android),
                targets.contains(&Target::Web),
            );
        }
        self
    }

    /// Opens the export sheet for the game folder or archive `path`, which the shelf does not list.
    fn open_package_path(&mut self, path: PathBuf) {
        match pack::inspect(&path) {
            Ok(info) => {
                self.pack_path = Some(path);
                self.show_package(0, &info);
            }
            Err(error) => {
                let message = tr::messages_cannot_package_display_error(path.display(), &error);
                self.screen.set_message(Some(&message), false);
            }
        }
    }

    /// Opens the export sheet for the listed game `at`.
    fn open_package(&mut self, at: usize) {
        let Some(game) = self.games.get(at) else {
            return;
        };
        // A game kept as a `.zip`, `.7z` or `.rar` is unpacked for the run: no folder is needed.
        match pack::inspect(&game.source_path) {
            Ok(info) => {
                self.pack_path = None;
                self.show_package(at, &info);
            }
            Err(error) => {
                let message = tr::messages_cannot_package_title_error(&game.title, &error);
                self.screen.set_message(Some(&message), false);
            }
        }
    }

    fn show_package(&mut self, at: usize, info: &pack::GameInfo) {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from);
        let out =
            self.pack_defaults.out.clone().unwrap_or_else(|| {
                pack::default_out_dir(&info.root, &info.safe_name, home.as_deref())
            });
        self.screen.show_package(
            at,
            &info.title,
            &info.summary,
            Some(&info.icon_png),
            &out.display().to_string(),
        );
        let (profile, status, failed) = ProfileSheet::open(
            info.manifest.as_deref(),
            info.manifest_dir.clone(),
            &self.pack_defaults,
        );
        self.screen.set_export_profile(&profile.profile());
        self.screen.set_export_profile_status(&status, failed);
        self.profile = profile;
    }

    /// A preset was picked in the distribution profile: its switches replace the sheet's.
    fn pick_preset(&mut self, preset: wolf_host::pack_config::PackPreset) {
        let profile = with_preset(self.screen.export_profile(), preset);
        self.screen.set_export_profile(&profile);
    }

    /// "Save easywolf.toml": writes the distribution profile into the game's folder.
    fn save_profile(&mut self) {
        let (status, failed) = match self.profile.save(&self.screen.export_profile()) {
            Ok(path) => (tr::messages_saved_display(path.display()), false),
            Err(error) => (error, true),
        };
        self.screen.set_export_profile_status(&status, failed);
    }

    /// Starts the packaging the export sheet asks for, on a worker thread.
    fn run_package(&mut self) {
        let form = self.screen.package_form();
        if self.pack_job.is_some() {
            return;
        }
        match self.package_request(&form) {
            Ok(request) => {
                self.pack_out = Some(request.out.clone());
                let cache = templates::cache_root(templates::CacheOs::current(), &|name| {
                    std::env::var(name).ok()
                });
                self.pack_job = Some(pack::spawn(request, cache));
                self.screen
                    .set_package_status("Starting...", PackageState::Running);
            }
            Err(error) => self.screen.set_package_status(&error, PackageState::Failed),
        }
    }

    /// What the export sheet asks for, as a request.
    fn package_request(&self, form: &PackageForm) -> Result<PackRequest, String> {
        let targets: Vec<Target> = Target::ALL
            .into_iter()
            .filter(|target| match target {
                Target::Windows => form.windows,
                Target::Linux => form.linux,
                Target::MacOs => form.macos,
                Target::Android => form.android,
                Target::Web => form.web,
            })
            .collect();
        if targets.is_empty() {
            return Err(tr::messages_choose_at_least_one_platform().to_owned());
        }
        let game = match &self.pack_path {
            Some(path) => path.clone(),
            None => self
                .games
                .get(form.game)
                .ok_or(tr::messages_that_game_is_not_on())?
                .source_path
                .clone(),
        };
        let out = form.out_dir.trim();
        if out.is_empty() {
            return Err(tr::messages_name_a_folder_for_the().to_owned());
        }
        let profile = self.screen.export_profile();
        check_profile(&profile)?;
        let title = form.title.trim();
        let edited = !title.is_empty() && title != form.opened_title.trim();
        let key = form.android_key.trim();
        let source = match &self.pack_defaults.template_dir {
            Some(dir) => Source::Dir(dir.clone()),
            None => Source::Release {
                tag: self
                    .pack_defaults
                    .release_tag
                    .clone()
                    .or_else(|| std::env::var(templates::RELEASE_TAG_ENV).ok())
                    .filter(|tag| !tag.trim().is_empty()),
            },
        };
        Ok(PackRequest {
            game,
            title: edited.then(|| title.to_owned()),
            targets,
            out: PathBuf::from(out),
            compress: self.pack_defaults.compress,
            arch: self.pack_defaults.arch,
            source,
            android_key: (!key.is_empty())
                .then(|| PathBuf::from(key))
                .or_else(|| self.pack_defaults.android_key.clone()),
            creator_key: pack::creator_key_path(crate::launch::data_home().as_deref()),
            soundfont: self.pack_defaults.soundfont.clone(),
            config: self.pack_defaults.config.clone(),
            preset: self.pack_defaults.preset,
            manifest: self.profile.manifest(&profile),
            embed_config: profile.embed_config,
            include_saves: profile.include_saves,
        })
    }

    /// Takes what the packaging worker said since the last call into the sheet. True when the
    /// sheet changed, so that the window must be drawn again.
    pub fn poll_pack(&mut self) -> bool {
        let Some(job) = &self.pack_job else {
            return false;
        };
        let mut changed = false;
        for update in job.poll() {
            changed = true;
            match update {
                Update::Progress(text) => {
                    self.screen.set_package_status(&text, PackageState::Running)
                }
                Update::Done(result) => {
                    self.pack_job = None;
                    match result {
                        Ok(outcome) if outcome.failed.is_empty() => self
                            .screen
                            .set_package_status(&outcome.summary(), PackageState::Done),
                        Ok(outcome) => self
                            .screen
                            .set_package_status(&outcome.summary(), PackageState::Failed),
                        Err(error) => self.screen.set_package_status(&error, PackageState::Failed),
                    }
                    break;
                }
            }
        }
        changed
    }

    /// "Open Output Folder": shows where the last export put its builds.
    fn open_output_folder(&mut self) {
        let Some(folder) = self.pack_out.clone() else {
            return;
        };
        if let Err(error) = pack::open_folder(&folder) {
            self.screen.set_message(Some(&error), false);
        }
    }

    /// Lists the games that are in the library now.
    pub fn refresh(&mut self) {
        self.games = self.library.scan();
        let mut kept = self.store.load();
        self.carry_split_favorites(&mut kept);
        for game in &mut self.games {
            game.is_favorite = kept.is_favorite(&game.slug);
        }
        let notes = self
            .games
            .iter()
            .map(|game| {
                if self.library.is_linked(&game.source_path) {
                    tr::messages_only_takes_it_off_the()
                } else if game.is_archive {
                    tr::messages_deletes_the_archive_from_the()
                } else {
                    tr::messages_deletes_its_copy_in_the()
                }
                .to_owned()
            })
            .collect();
        self.screen.set_games(&self.games, notes);
        let names = wolf_host::ArchiveNames::of(&self.library.registry);
        let data_home = launch::data_home();
        let saves: Vec<u32> = self
            .games
            .iter()
            .map(|game| saves_of(game, names, data_home.as_deref()))
            .collect();
        let patches: Vec<u32> = self
            .games
            .iter()
            .map(|game| self.patches_on(&game.slug))
            .collect();
        self.screen.set_counts(&saves, &patches);
    }

    /// Lets the launch chime ring out before the game starts ([`UiFeedback::settle`]).
    fn settle(&mut self) {
        self.feedback.settle();
    }

    /// Answers what the player pressed. `Some` is the game chosen.
    pub fn handle(&mut self, event: LauncherUiEvent) -> Option<PathBuf> {
        if event == LauncherUiEvent::DeclineSavesImport
            && let Some(at) = self.decline_own_saves()
        {
            return self.launch(at);
        }
        // Every event is named: a new one does not compile until the shelf says what it does.
        match event {
            LauncherUiEvent::Launch(at) | LauncherUiEvent::InstallGame(at) => {
                return self.launch(at);
            }
            LauncherUiEvent::Remove(at) => self.remove(at),
            LauncherUiEvent::AddGameFolder => self.pick(PickKind::GameFolder),
            LauncherUiEvent::AddGameFile => self.pick(PickKind::GameFile),
            LauncherUiEvent::OpenSettings => self.open_settings(),
            LauncherUiEvent::OpenGameSettings(at) => self.open_game_settings(at),
            LauncherUiEvent::ToggleFavorite(at) => self.toggle_favorite(at),
            LauncherUiEvent::ChangeIcon => self.pick(PickKind::Image),
            LauncherUiEvent::SaveDetails(at) => self.save_details(at),
            LauncherUiEvent::OpenPackage(at) => self.open_package(at),
            LauncherUiEvent::OpenGameFolder(at) => self.open_game_folder(at),
            LauncherUiEvent::OpenSavesFolder(at) => self.open_saves_folder(at),
            LauncherUiEvent::OpenSaves(_)
            | LauncherUiEvent::ExportSaves
            | LauncherUiEvent::ImportSavesFolder
            | LauncherUiEvent::ImportSavesFile
            | LauncherUiEvent::ConfirmSavesImport
            | LauncherUiEvent::DeclineSavesImport
            | LauncherUiEvent::UndoSaves
            | LauncherUiEvent::RestoreSaveCopy(_)
            | LauncherUiEvent::OpenPatches(_)
            | LauncherUiEvent::AddPatchFolder
            | LauncherUiEvent::AddPatchFile
            | LauncherUiEvent::TogglePatch(_)
            | LauncherUiEvent::MovePatchUp(_)
            | LauncherUiEvent::MovePatchDown(_)
            | LauncherUiEvent::RemovePatch(_)
            | LauncherUiEvent::ResetPatches
            | LauncherUiEvent::CancelImport => self.manage(event),
            // Home screen shortcuts are Android's: this shelf offers no row for one.
            LauncherUiEvent::AddHomeShortcut(_) => {}
            LauncherUiEvent::RunPackage(_) => self.run_package(),
            LauncherUiEvent::OpenPackageFolder => self.open_output_folder(),
            LauncherUiEvent::PackagePreset(preset) => self.pick_preset(preset),
            LauncherUiEvent::SavePackageProfile => self.save_profile(),
            LauncherUiEvent::DismissMessage => self.screen.set_message(None, false),
            LauncherUiEvent::ViewUpdate => self.view_update(),
            LauncherUiEvent::DismissUpdate => self.dismiss_update(),
            // Says that the details sheet came up; the desktop adds nothing to it.
            LauncherUiEvent::OpenDetails(_) => {}
            // The buttons of these are not on the desktop shelf. One that shows all the same
            // says so instead of doing nothing.
            LauncherUiEvent::ExtractGame(_)
            | LauncherUiEvent::DuplicateCancel
            | LauncherUiEvent::DuplicateKeepBoth
            | LauncherUiEvent::DuplicateReplace
            | LauncherUiEvent::KeepArchive
            | LauncherUiEvent::DeleteArchive
            | LauncherUiEvent::AllowSharedFolder
            | LauncherUiEvent::SkipSharedFolder
            | LauncherUiEvent::Option(_) => {
                log::warn!("the shelf has no action for {event:?}");
                self.screen
                    .set_message(Some(tr::messages_that_is_not_available_on()), false);
            }
        }
        None
    }

    /// Starts game `at`: the answer is its path.
    fn launch(&mut self, at: usize) -> Option<PathBuf> {
        let game = self.games.get(at)?.clone();
        if !game.source_path.exists() {
            self.say_not_found(&game);
            return None;
        }
        if game.is_installable {
            let message = tr::messages_title_is_an_archive_unpack(&game.title);
            self.screen.set_message(Some(&message), false);
            return None;
        }
        if !self.can_save(&game) && self.warned.as_deref() != Some(&*game.source_path) {
            self.warned = Some(game.source_path.clone());
            let message = tr::messages_title_is_in_a_folder(&game.title);
            self.screen.set_message(Some(&message), false);
            return None;
        }
        self.screen.set_message(None, false);
        // Only an archive: a game folder's own saves are where the game reads them.
        if game.is_archive && self.ask_own_saves(&game) {
            return None;
        }
        if let Some(state) = self.library.state() {
            state.record_played_now(&game.slug);
        }
        self.chosen = self.library_root().map(|library| Play {
            path: game.source_path.clone(),
            library,
            slug: game.slug.clone(),
        });
        Some(game.source_path)
    }

    /// Whether `game` has somewhere its saves can be written.
    fn can_save(&self, game: &GameDescriptor) -> bool {
        let names = ArchiveNames::of(&self.library.registry);
        match launch::resolve(Some(&game.source_path), names) {
            // An archive's saves go beside it, or among the player's data: the game says when
            // neither can be made.
            GameSource::Archive(_) => true,
            GameSource::Disk(_) => {
                save_folder_of(game, names, None).is_none_or(|folder| can_save_into(&folder))
            }
        }
    }

    fn say_not_found(&mut self, game: &GameDescriptor) {
        let message = tr::messages_cannot_find_display_it_may(game.source_path.display());
        self.screen.set_message(Some(&message), false);
    }

    /// The folder the library keeps its own files in.
    fn library_root(&self) -> Option<PathBuf> {
        let paths = self.library.paths.as_ref()?;
        paths.settings_dir.parent().map(Path::to_path_buf)
    }

    /// The game that was chosen, once.
    pub fn take_chosen(&mut self) -> Option<Play> {
        self.chosen.take()
    }

    /// Puts up the loading screen of the game of `slug`.
    fn show_starting(&mut self, slug: &str) {
        let at = self.games.iter().position(|game| game.slug == slug);
        self.screen.set_loading(at);
    }

    /// Takes the loading screen down.
    fn end_starting(&mut self) {
        self.screen.set_loading(None);
    }

    /// Looks again at what the game that just closed may have changed: its saves, when it was
    /// played, and the settings, which the game writes too.
    pub fn game_closed(&mut self, ran_well: bool) {
        self.session.adopt(self.store.load());
        self.refresh();
        if !ran_well {
            self.screen
                .set_message(Some(tr::messages_the_game_closed_with_an()), false);
        }
    }

    /// "Open Game Folder".
    pub fn open_game_folder(&mut self, at: usize) {
        let Some(game) = self.games.get(at).cloned() else {
            return;
        };
        match game_folder_of(&game) {
            Some(folder) => self.open_folder(&folder),
            None => self.say_not_found(&game),
        }
    }

    /// "Open Saves Folder".
    pub fn open_saves_folder(&mut self, at: usize) {
        let Some(game) = self.games.get(at).cloned() else {
            return;
        };
        if !game.source_path.exists() {
            self.say_not_found(&game);
            return;
        }
        let names = ArchiveNames::of(&self.library.registry);
        match save_folder_of(&game, names, launch::data_home().as_deref())
            .filter(|folder| folder.is_dir())
        {
            Some(folder) => self.open_folder(&folder),
            None => {
                let message = tr::messages_title_has_no_saves_yet(&game.title);
                self.screen.set_message(Some(&message), true);
            }
        }
    }

    fn open_folder(&mut self, folder: &Path) {
        if let Err(error) = pack::open_folder(folder) {
            self.screen.set_message(Some(&error), false);
        }
    }

    fn remove(&mut self, at: usize) {
        let Some(game) = self.games.get(at).cloned() else {
            return;
        };
        let linked = self.library.is_linked(&game.source_path);
        match self.library.remove(&game) {
            Ok(()) => {
                self.refresh();
                let message = if linked {
                    tr::messages_removed_title_from_the_library(&game.title)
                } else {
                    tr::messages_removed_title(&game.title)
                };
                self.screen.set_message(Some(&message), true);
            }
            Err(error) => self.screen.set_message(Some(&error), false),
        }
    }

    /// Writes how the library shows and where the window is, when either changed.
    fn remember(&mut self, window: Option<Spot>) {
        let mut memory = self.memory.clone();
        memory.take_from(&self.screen);
        if window.is_some() {
            memory.window = window;
        }
        if memory != self.memory {
            self.memory = memory;
            if let Some(root) = self.library_root() {
                self.memory.save(&root);
            }
        }
    }

    /// Answers every press the screen has seen. `Some` is the game chosen.
    pub fn pump(&mut self) -> Option<PathBuf> {
        let mut chosen = None;
        self.poll_pack();
        self.poll_work();
        for event in self.screen.take_events() {
            chosen = chosen.or(self.handle(event));
        }
        // A game that waited for its saves to be imported is chosen by the work itself.
        chosen = chosen.or_else(|| self.chosen.as_ref().map(|play| play.path.clone()));
        self.feel_cues();
        chosen
    }

    /// Whether the settings modal is open over the shelf: it then takes every key and press.
    pub fn settings_are_open(&self) -> bool {
        self.session.is_open()
    }

    /// Whether the pointer belongs to the modal: it is open, or a press that began on it has not
    /// come up yet (a press can close the modal, its release is still the modal's).
    pub fn settings_have_the_pointer(&self) -> bool {
        self.session.is_open() || self.modal_held
    }

    /// Opens the system settings over the shelf (the gear of the top bar).
    pub fn open_settings(&mut self) {
        if self.session.is_open() {
            return;
        }
        // The shelf edits the settings every game starts from, not one game's overrides.
        self.session.set_context(SettingsContext::System, false);
        self.screen.set_message(None, false);
        self.session.open();
    }

    /// What has to follow a change the player made in the modal: the file is written (a held
    /// button defers it, so a slider drag saves once) and "Export Logs" is answered.
    fn settings_touched(&mut self, held: bool) {
        self.keep_settings(held);
        self.serve_update_requests();
        if self.session.take_log_export() {
            let status = (self.export_logs)();
            self.session.set_export_status(status);
        }
    }

    /// Writes the edits that are still waiting; called when the shelf ends.
    pub fn flush_settings(&mut self) {
        self.modal_held = false;
        self.settings_touched(false);
    }

    /// Whether a game is selected, for F2 and Delete to act on.
    fn has_selection(&self) -> bool {
        self.screen.selected_game().is_some()
    }

    /// An arrow or Tab: the focus moves, and its ring shows.
    pub fn focus_key(&mut self, key: NamedKey) {
        self.screen.set_input_hint_mode(InputHintMode::Keyboard);
        let columns = self.screen.columns();
        match key {
            NamedKey::ArrowLeft => self.screen.focus_prev(),
            NamedKey::ArrowRight => self.screen.focus_next(),
            NamedKey::Tab => self.screen.focus_tab(),
            NamedKey::ArrowUp => self.screen.focus_up(columns),
            NamedKey::ArrowDown => self.screen.focus_down(columns),
            _ => {}
        }
    }

    /// A shortcut of the shelf: Ctrl+F (Cmd+F on a Mac) searches, Delete asks to remove the
    /// game picked. `command` is the platform's command key. True when it did something.
    pub fn shortcut(&mut self, code: KeyCode, command: bool) -> bool {
        if self.session.is_open() {
            return false;
        }
        match code {
            KeyCode::KeyF if command => self.screen.open_search(),
            KeyCode::Delete if self.has_selection() => self.screen.ask_focused_remove(),
            KeyCode::Backspace if command && cfg!(target_os = "macos") => {
                self.has_selection() && self.screen.ask_focused_remove()
            }
            _ => false,
        }
    }

    /// The pointer is at window pixel `(x, y)` with no button held: what is under it lights up.
    /// True when the window must be drawn again.
    pub fn hover(&mut self, x: f32, y: f32) -> bool {
        self.screen.dispatch_pointer(x, y, PointerPhase::Move);
        self.screen.refresh()
    }

    /// A key for the settings modal: `F2` opens and closes it, and while it is open it takes every
    /// key. True when the key was taken.
    pub fn settings_key(&mut self, code: KeyCode, repeat: bool) -> bool {
        let was_open = self.session.is_open();
        if is_toggle_key(code) {
            if !repeat {
                if was_open {
                    self.session.toggle();
                } else if self.screen.has_dialog() || self.screen.wants_text_input() {
                    return true;
                } else if !self.has_selection() || !self.screen.open_focused_details() {
                    // Without a game picked by the keys, the key opens the settings.
                    self.open_settings();
                }
                self.settings_touched(false);
            }
            return true;
        }
        if !was_open {
            return false;
        }
        if let Some(nav) = nav_key(code)
            && (!repeat || repeats(nav))
        {
            self.session.nav(nav);
            self.settings_touched(false);
        }
        true
    }

    /// The left button went down at window pixel `(x, y)` of a window of `size`. True when the
    /// open modal took it.
    pub fn modal_press(&mut self, (x, y): (i32, i32), (width, height): (u32, u32)) -> bool {
        if !self.session.is_open() {
            return false;
        }
        self.modal_held = true;
        self.session.press(x, y, width, height);
        self.settings_touched(true);
        true
    }

    /// The pointer moved with the left button held on the modal: a drag over a slider.
    pub fn modal_drag(&mut self, (x, y): (i32, i32), (width, height): (u32, u32)) {
        if self.modal_held && self.session.drag(x, y, width, height) {
            self.settings_touched(true);
        }
    }

    /// The left button came up: lifting is what activates a button, a switch or a tab. True when
    /// the press it ends was the modal's.
    pub fn modal_release(&mut self, (x, y): (i32, i32), (width, height): (u32, u32)) -> bool {
        if !std::mem::take(&mut self.modal_held) {
            return false;
        }
        self.session.release(x, y, width, height);
        self.settings_touched(false);
        true
    }

    /// The pointer left the window, or the system took the press back.
    pub fn modal_cancel(&mut self) {
        if std::mem::take(&mut self.modal_held) {
            self.session.cancel();
            self.settings_touched(false);
        }
    }

    /// A turn of the wheel at window pixel `(x, y)`. True when the open modal took it.
    pub fn modal_scroll(
        &mut self,
        (x, y): (i32, i32),
        (dx, dy): (f32, f32),
        (width, height): (u32, u32),
    ) -> bool {
        self.session.scroll(x, y, dx, dy, width, height)
    }

    /// Whether something of the modal moves, so the window must be drawn again.
    pub fn settings_are_animating(&self) -> bool {
        self.session.is_open() && self.session.is_animating()
    }

    /// Draws the shelf into `buffer` (`width` x `height` softbuffer pixels) with the modal over
    /// it when it is open.
    pub fn render(&mut self, buffer: &mut [u32], width: u32, height: u32) {
        self.screen.render(buffer, width, height);
        if self.session.is_open() {
            let layer = self.session.compose(width, height, &HudStats::default());
            composite_onto(
                layer,
                buffer,
                width,
                height,
                from_surface_pixel,
                to_surface_pixel,
            );
        }
        self.feel_cues();
    }
}

/// Puts `window` back where it was left, when that place is still on a screen; else it stays
/// where [`library_window::fit_to_screen`] put it.
fn put_back(window: &Window, spot: Option<Spot>) {
    let Some(spot) = spot else {
        return;
    };
    let screens: Vec<_> = window
        .available_monitors()
        .map(|monitor| {
            let at = monitor.position();
            let size = monitor.size();
            ((at.x, at.y), (size.width, size.height))
        })
        .collect();
    if memory::is_reachable(spot, &screens) {
        let _ = window.request_inner_size(PhysicalSize::new(spot.size.0, spot.size.1));
        window.set_outer_position(PhysicalPosition::new(spot.position.0, spot.position.1));
    }
    if spot.maximized {
        window.set_maximized(true);
    }
}

/// A window's scale factor as the launcher takes it.
fn narrowed(scale: f64) -> f32 {
    // Scale factors are small numbers.
    #[allow(clippy::cast_possible_truncation)]
    let scale = scale as f32;
    scale
}

type Surface = softbuffer::Surface<Arc<Window>, Arc<Window>>;

/// The shelf in a window.
struct ShelfApp {
    shelf: Shelf,
    window: Option<Arc<Window>>,
    // Field order is drop order: the surface goes before its window.
    surface: Option<Surface>,
    pointer: (f32, f32),
    pressed: bool,
    /// The keys held besides the one pressed.
    modifiers: winit::keyboard::ModifiersState,
    /// The options the shelf was started with, which each game it plays gets too.
    options: Vec<OsString>,
    /// The game that is running, while the shelf is out of sight.
    running: Option<std::process::Child>,
    /// Set while the running game has not said that it is up: the shelf stays in sight behind
    /// its loading screen until then.
    waiting: Option<Waiting>,
    failure: Option<String>,
}

impl ShelfApp {
    fn redraw(&self) {
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    /// Where the window is now; `None` while there is none or it is minimised.
    fn spot(&self) -> Option<Spot> {
        let window = self.window.as_ref()?;
        if window.is_minimized() == Some(true) {
            return None;
        }
        let size = window.inner_size();
        if size.width == 0 || size.height == 0 {
            return None;
        }
        let maximized = window.is_maximized();
        // A maximised window keeps the place it had before.
        if maximized && let Some(before) = self.shelf.memory.window {
            return Some(Spot {
                maximized,
                ..before
            });
        }
        let position = window.outer_position().ok()?;
        Some(Spot {
            position: (position.x, position.y),
            size: (size.width, size.height),
            maximized,
        })
    }

    fn finish(&mut self, event_loop: &ActiveEventLoop) {
        let spot = self.spot();
        self.shelf.remember(spot);
        self.shelf.flush_settings();
        event_loop.exit();
    }

    /// Answers what the player pressed, and ends the shelf if a game was chosen.
    fn answer(&mut self) {
        if self.shelf.pump().is_some() {
            self.play();
        }
        self.redraw();
    }

    /// Starts the chosen game. The shelf shows its loading screen until the game is up, then
    /// stays out of sight until it ends.
    fn play(&mut self) {
        let Some(play) = self.shelf.take_chosen() else {
            return;
        };
        if self.running.is_some() {
            return;
        }
        let spot = self.spot();
        self.shelf.remember(spot);
        self.shelf.flush_settings();
        self.shelf.settle();
        let waiting = Waiting::new(Instant::now());
        match play.start(&self.options, waiting.path()) {
            Ok(child) => {
                self.running = Some(child);
                self.pointer_left();
                self.pressed = false;
                self.shelf.show_starting(&play.slug);
                self.waiting = Some(waiting);
            }
            Err(error) => self.shelf.screen.set_message(Some(&error), false),
        }
    }

    /// Brings the shelf back once the game has ended.
    fn watch_the_game(&mut self) {
        let Some(child) = &mut self.running else {
            return;
        };
        let ran_well = match child.try_wait() {
            Ok(None) => return,
            Ok(Some(status)) => status.success(),
            Err(_) => false,
        };
        self.running = None;
        self.waiting = None;
        self.shelf.end_starting();
        self.shelf.game_closed(ran_well);
        if let Some(window) = &self.window {
            window.set_visible(true);
            window.focus_window();
            window.request_redraw();
        }
    }

    fn draw(&mut self) {
        let (Some(window), Some(surface)) = (&self.window, &mut self.surface) else {
            return;
        };
        let size = window.inner_size();
        let (Some(width), Some(height)) =
            (NonZeroU32::new(size.width), NonZeroU32::new(size.height))
        else {
            return;
        };
        if let Err(error) = surface.resize(width, height) {
            eprintln!("Failed to resize surface: {error}");
            return;
        }
        let mut buffer = match surface.buffer_mut() {
            Ok(buffer) => buffer,
            Err(error) => {
                eprintln!("Failed to acquire surface buffer: {error}");
                return;
            }
        };
        self.shelf.render(&mut buffer, size.width, size.height);
        window.pre_present_notify();
        if let Err(error) = buffer.present() {
            eprintln!("Failed to present frame: {error}");
        }
    }

    /// The window's size and the pointer on it, in the whole pixels the modal is hit with.
    fn modal_spot(&self) -> ((i32, i32), (u32, u32)) {
        let size = self.window.as_ref().map_or((0, 0), |window| {
            let size = window.inner_size();
            (size.width, size.height)
        });
        #[allow(clippy::cast_possible_truncation)]
        let spot = (self.pointer.0 as i32, self.pointer.1 as i32);
        (spot, size)
    }

    fn key(&mut self, key: &Key, text: Option<&str>) {
        if let Key::Named(
            named @ (NamedKey::ArrowLeft
            | NamedKey::ArrowRight
            | NamedKey::Tab
            | NamedKey::ArrowUp
            | NamedKey::ArrowDown),
        ) = key
        {
            self.shelf.focus_key(*named);
            return;
        }
        let screen = &mut self.shelf.screen;
        match key {
            Key::Named(NamedKey::Enter) => {
                screen.press_primary();
            }
            Key::Named(NamedKey::Escape) => {
                screen.back();
            }
            Key::Named(NamedKey::Backspace) if screen.wants_text_input() => screen.backspace(),
            _ if screen.wants_text_input() => {
                if let Some(text) = text.filter(|text| !text.chars().any(char::is_control)) {
                    screen.type_text(text);
                }
            }
            _ => {}
        }
    }
}

impl ShelfApp {
    /// A key went down: the settings modal and the shortcuts first, then the shelf.
    fn keyboard(&mut self, event: &winit::event::KeyEvent) {
        let command = if cfg!(target_os = "macos") {
            self.modifiers.super_key()
        } else {
            self.modifiers.control_key()
        };
        let taken = match event.physical_key {
            PhysicalKey::Code(code) => {
                self.shelf.settings_key(code, event.repeat)
                    || (!event.repeat && self.shelf.shortcut(code, command))
            }
            PhysicalKey::Unidentified(_) => false,
        };
        if !taken {
            self.key(&event.logical_key, event.text.as_deref());
        }
        self.answer();
    }

    /// The pointer left the window with no button held: nothing stays lit.
    fn pointer_left(&mut self) {
        self.shelf
            .screen
            .dispatch_pointer(self.pointer.0, self.pointer.1, PointerPhase::Cancel);
        if self.shelf.screen.refresh() {
            self.redraw();
        }
    }

    /// The pointer moved to `spot`: a drag on the settings modal, or a move of a press on the
    /// shelf.
    fn cursor_moved(&mut self, spot: (f32, f32)) {
        self.pointer = spot;
        if self.shelf.settings_have_the_pointer() {
            let (at, size) = self.modal_spot();
            self.shelf.modal_drag(at, size);
            self.redraw();
        } else if self.pressed {
            self.shelf
                .screen
                .dispatch_pointer(spot.0, spot.1, PointerPhase::Move);
            self.redraw();
        } else if self.shelf.hover(spot.0, spot.1) {
            self.redraw();
        }
    }

    /// The left button went down (`pressed`) or up: on the settings modal when it has the
    /// pointer, else on the shelf.
    fn left_button(&mut self, pressed: bool) {
        if self.shelf.settings_have_the_pointer() {
            let (at, size) = self.modal_spot();
            if pressed {
                self.shelf.modal_press(at, size);
            } else {
                self.shelf.modal_release(at, size);
            }
            return;
        }
        let (x, y) = self.pointer;
        self.pressed = pressed;
        let phase = if pressed {
            PointerPhase::Press
        } else {
            PointerPhase::Release
        };
        self.shelf.screen.dispatch_pointer(x, y, phase);
    }

    /// A turn of the wheel: the open settings modal scrolls, else the shelf under the pointer.
    fn wheel(&mut self, delta: MouseScrollDelta) {
        let (dx, dy) = match delta {
            MouseScrollDelta::LineDelta(x, y) => (x * WHEEL_LINE_PIXELS, y * WHEEL_LINE_PIXELS),
            #[allow(clippy::cast_possible_truncation)]
            MouseScrollDelta::PixelDelta(pixels) => (pixels.x as f32, pixels.y as f32),
        };
        let (at, size) = self.modal_spot();
        if self.shelf.settings_are_open() {
            self.shelf.modal_scroll(at, (dx, dy), size);
            self.redraw();
        } else if self.shelf.screen.scroll(at.0, at.1, dx, dy) {
            self.redraw();
        }
    }
}

impl ApplicationHandler for ShelfApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attributes = Window::default_attributes()
            .with_title("EasyWolf")
            .with_inner_size(LogicalSize::new(PREFERRED.0, PREFERRED.1))
            // Shown once it is sized and placed, so it does not jump.
            .with_visible(false);
        let window = match event_loop.create_window(attributes) {
            Ok(window) => Arc::new(window),
            Err(error) => {
                self.failure = Some(format!("could not open the window: {error}"));
                event_loop.exit();
                return;
            }
        };
        library_window::fit_to_screen(&window);
        put_back(&window, self.shelf.memory.window);
        window.set_visible(true);
        let surface = softbuffer::Context::new(window.clone())
            .and_then(|context| Surface::new(&context, window.clone()));
        match surface {
            Ok(surface) => self.surface = Some(surface),
            Err(error) => {
                self.failure = Some(format!("could not present the window: {error}"));
                event_loop.exit();
                return;
            }
        }
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        {
            self.shelf.picker = actions::system_picker(window.clone());
        }
        self.shelf
            .screen
            .set_pixel_scale(narrowed(window.scale_factor()));
        window.request_redraw();
        self.window = Some(window);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => self.finish(event_loop),
            WindowEvent::RedrawRequested => self.draw(),
            WindowEvent::Resized(_) => self.redraw(),
            WindowEvent::ScaleFactorChanged {
                scale_factor,
                mut inner_size_writer,
            } => {
                if let Some(window) = &self.window {
                    keep_size_across_scale_change(
                        event_loop,
                        window.inner_size(),
                        &mut inner_size_writer,
                    );
                }
                self.shelf.screen.set_pixel_scale(narrowed(scale_factor));
                self.redraw();
            }
            // A game copied in while the shelf was behind another window is there on return.
            WindowEvent::Focused(true) => {
                self.shelf.refresh();
                self.redraw();
            }
            WindowEvent::DroppedFile(path) => {
                self.shelf.add_dropped(&path);
                self.redraw();
            }
            WindowEvent::CursorMoved { position, .. } => {
                #[allow(clippy::cast_possible_truncation)]
                self.cursor_moved((position.x as f32, position.y as f32));
            }
            WindowEvent::CursorLeft { .. } if self.shelf.settings_have_the_pointer() => {
                self.shelf.modal_cancel();
                self.redraw();
            }
            WindowEvent::CursorLeft { .. } if !self.pressed => self.pointer_left(),
            WindowEvent::ModifiersChanged(modifiers) => self.modifiers = modifiers.state(),
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Right,
                ..
            } if !self.shelf.settings_have_the_pointer() => {
                self.shelf
                    .screen
                    .dispatch_secondary(self.pointer.0, self.pointer.1);
                self.answer();
            }
            WindowEvent::CursorLeft { .. } if self.pressed => {
                self.pressed = false;
                self.shelf.screen.dispatch_pointer(
                    self.pointer.0,
                    self.pointer.1,
                    PointerPhase::Cancel,
                );
                self.redraw();
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => {
                self.left_button(state == ElementState::Pressed);
                self.answer();
            }
            WindowEvent::MouseWheel { delta, .. } => self.wheel(delta),
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                self.keyboard(&event);
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // Slint's timers (a long press) and animations (a flick) move with the clock, not with
        // events: look at them a few times a second, and draw while something moves.
        self.shelf.screen.advance(Duration::ZERO);
        if self.shelf.screen.is_animating() || self.shelf.settings_are_animating() {
            self.redraw();
        }
        if self.shelf.poll_updates() {
            self.redraw();
        }
        let packed = self.shelf.poll_pack();
        if self.shelf.poll_work() || packed {
            self.redraw();
        }
        self.watch_the_game();
        self.watch_the_start();
        self.answer_timers();
        self.shelf.remember(None);
        // The loading screen's bar moves at the pace of a display.
        let pause = if self.waiting.is_some() { FRAME } else { TICK };
        event_loop.set_control_flow(ControlFlow::wait_duration(pause));
    }
}

impl ShelfApp {
    /// Puts the shelf out of sight once the game it started is up. The window is only hidden,
    /// never raised or focused, so the game's window keeps both.
    fn watch_the_start(&mut self) {
        if !self
            .waiting
            .as_ref()
            .is_some_and(|waiting| waiting.is_over(Instant::now()))
        {
            return;
        }
        self.waiting = None;
        self.shelf.end_starting();
        if let Some(window) = &self.window {
            window.set_visible(false);
        }
    }

    /// What a timer of the screen put (a long press opens a sheet).
    fn answer_timers(&mut self) {
        if self.shelf.pump().is_some() {
            self.play();
        }
    }
}

/// Shows the shelf of `library` on `event_loop` until the player closes the window; a game
/// chosen there runs as a program of its own with `options`, and the shelf comes back after it. The settings the player edits there are kept in `store`. `pack` is `--pack`: the export
/// sheet then opens for its game, and its flags are what the sheet starts from.
///
/// # Errors
///
/// The window cannot be opened or presented to.
pub fn run(
    event_loop: &mut EventLoop<()>,
    library: DiskLibrary,
    store: SettingsStore,
    pack: Option<PackCommand>,
    releases: Option<Releases>,
    options: Vec<OsString>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut shelf = Shelf::new(library, store).with_feedback(UiFeedback::on_device());
    if let Some(releases) = releases {
        shelf = shelf.with_releases(releases);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        shelf.auto_check_updates(now);
    }
    let mut app = ShelfApp {
        shelf: match pack {
            Some(command) => shelf.with_pack(command),
            None => shelf,
        },
        window: None,
        surface: None,
        pointer: (0.0, 0.0),
        pressed: false,
        modifiers: winit::keyboard::ModifiersState::empty(),
        options,
        running: None,
        waiting: None,
        failure: None,
    };
    event_loop.run_app_on_demand(&mut app)?;
    match app.failure {
        Some(failure) => Err(failure.into()),
        None => Ok(()),
    }
}

#[cfg(test)]
mod pc_tests;
#[cfg(test)]
mod update_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack::Arch;
    use pretty_assertions::assert_eq;
    use wolf_host_ui::{ModalSpot, SettingsPresentation, SettingsTab};

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("easywolf-shelf-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn store_in(root: &Path) -> SettingsStore {
        SettingsStore::new(root.join("settings.json"))
    }

    fn shelf_in(root: &Path) -> Shelf {
        Shelf::new(
            disk_library(root.to_path_buf(), Rc::new(ContainerRegistry::default())),
            store_in(root),
        )
    }

    /// A shelf whose "Export Logs" records its calls instead of writing a file.
    fn exporting_shelf(root: &Path) -> (Shelf, Rc<std::cell::Cell<u32>>) {
        let mut shelf = shelf_in(root);
        let calls = Rc::new(std::cell::Cell::new(0));
        let counted = Rc::clone(&calls);
        shelf.export_logs = Box::new(move || {
            counted.set(counted.get() + 1);
            "Saved to ~/easywolf.log".to_owned()
        });
        (shelf, calls)
    }

    #[test]
    fn the_games_folder_beside_the_executable_is_the_library_when_it_is_there() {
        let exe = scratch("beside");
        let home = scratch("home");
        // Without the folder the data folder is used.
        assert_eq!(
            library_root(Some(&exe), Some(&home)),
            Some(home.join("easywolf"))
        );
        std::fs::create_dir(exe.join("Games")).unwrap();
        assert_eq!(library_root(Some(&exe), Some(&home)), Some(exe.clone()));
        // With no data folder at all the executable's is all there is.
        let bare = scratch("bare");
        assert_eq!(library_root(Some(&bare), None), Some(bare.clone()));
        assert_eq!(library_root(None, None), None);
        for dir in [exe, home, bare] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn the_shelf_shows_a_loading_screen_for_the_game_it_starts() {
        let root = scratch("loading");
        std::fs::create_dir_all(root.join("Games/First/Data/BasicData")).unwrap();
        std::fs::write(root.join("Games/First/Data/BasicData/Game.dat"), b"").unwrap();
        let mut shelf = shelf_in(&root);
        let slug = shelf.games[0].slug.clone();
        shelf.show_starting(&slug);
        assert!(shelf.screen.is_loading());
        shelf.end_starting();
        assert!(!shelf.screen.is_loading());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_empty_shelf_makes_its_games_folder_and_lists_nothing() {
        let root = scratch("empty");
        let shelf = shelf_in(&root);
        assert!(root.join("Games").is_dir());
        assert!(shelf.games.is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_game_dropped_onto_the_window_is_listed_where_it_is_and_chosen() {
        let root = scratch("drop");
        let dropped = scratch("dropped").join("My Game");
        std::fs::create_dir_all(dropped.join("Data/BasicData")).unwrap();
        std::fs::write(dropped.join("Data/BasicData/Game.dat"), b"").unwrap();
        let mut shelf = shelf_in(&root);
        shelf.add_dropped(&dropped);
        assert!(!root.join("Games/My Game").exists(), "nothing is copied");
        assert_eq!(shelf.games[0].source_path, dropped);
        // What the library lists is what the player can choose; if the fixture is a game to it.
        if let Some(game) = shelf.games.first() {
            let source = game.source_path.clone();
            assert_eq!(shelf.handle(LauncherUiEvent::Launch(0)), Some(source));
        }
        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(dropped.parent().unwrap());
    }

    /// A listed game folder of `title` at `source`, as the library would list it.
    fn listed(title: &str, source: &Path, archive: bool) -> GameDescriptor {
        GameDescriptor {
            title: title.to_owned(),
            slug: title.to_lowercase(),
            icon: None,
            source_path: source.to_path_buf(),
            is_archive: archive,
            engine_version: String::new(),
            game_version: None,
            is_installable: false,
            is_favorite: false,
            is_new: false,
            last_played: None,
        }
    }

    #[test]
    fn the_cards_count_the_saves_where_the_player_keeps_them_and_make_no_folder() {
        let root = scratch("save-counts");
        let games = root.join("Games");
        let folder = packable_game(&games, "Alpha");
        packable_game(&games, "Beta");
        let archive =
            wolf_host::sideload::test_support::zip(&[(b"Data/BasicData/Game.dat", b"x", false)]);
        std::fs::write(games.join("Gamma.zip"), &archive).unwrap();
        std::fs::write(games.join("Delta.zip"), &archive).unwrap();
        let mut shelf = shelf_in(&root);
        let count_of = |shelf: &Shelf, name: &str| {
            let at = shelf
                .games
                .iter()
                .position(|game| game.source_path.file_stem().unwrap() == name)
                .unwrap();
            shelf.screen.save_counts()[at]
        };
        assert_eq!(shelf.screen.save_counts(), [0; 4]);
        for made in ["Games/Beta/Save", "Games/Gamma.saves", "Games/Delta.saves"] {
            assert!(!root.join(made).exists(), "{made}");
        }

        // What a game leaves once it was played.
        for (dir, names) in [
            (folder.join("save"), &["SaveData01.sav", "System.sav"][..]),
            (
                games.join("Gamma.saves/Save"),
                &["SaveData01.sav", "AutoSave.sav"][..],
            ),
        ] {
            std::fs::create_dir_all(&dir).unwrap();
            for name in names {
                std::fs::write(dir.join(name), b"s").unwrap();
            }
        }
        shelf.refresh();
        assert_eq!(count_of(&shelf, "Alpha"), 1);
        assert_eq!(count_of(&shelf, "Beta"), 0);
        assert_eq!(count_of(&shelf, "Gamma"), 2);
        assert_eq!(count_of(&shelf, "Delta"), 0);
        std::fs::remove_dir_all(root).unwrap();
    }

    /// A game folder with a loose `Data/BasicData`, as the packer wants it.
    fn packable_game(parent: &Path, name: &str) -> PathBuf {
        let game = parent.join(name);
        std::fs::create_dir_all(game.join("Data/BasicData")).unwrap();
        std::fs::write(game.join("Data/BasicData/Game.dat"), b"x").unwrap();
        game
    }

    /// A shelf that lists `games`, with its exports going below `out`.
    fn packing_shelf(root: &Path, games: Vec<GameDescriptor>, out: &Path) -> Shelf {
        let mut shelf = shelf_in(root);
        shelf.screen.set_games(&games, Vec::new());
        shelf.games = games;
        shelf.pack_defaults.out = Some(out.to_path_buf());
        shelf
    }

    fn wait_for_the_export(shelf: &mut Shelf) -> (wolf_host_ui::PackageState, String) {
        for _ in 0..400 {
            shelf.poll_pack();
            let (state, text) = shelf.screen.package_status();
            if state != wolf_host_ui::PackageState::Running {
                return (state, text);
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("the export did not end");
    }

    #[test]
    fn the_game_sheets_export_row_opens_the_export_sheet_for_the_game() {
        let root = scratch("pack-open");
        let out = root.join("exports");
        let game = packable_game(&root, "Shelf Game");
        let mut shelf = packing_shelf(&root, vec![listed("Shelf Game", &game, false)], &out);
        assert_eq!(shelf.handle(LauncherUiEvent::OpenPackage(0)), None);
        assert!(shelf.screen.package_is_open());
        let form = shelf.screen.package_form();
        assert_eq!(form.game, 0);
        assert_eq!(form.out_dir, out.display().to_string());
        assert!(!form.title.is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    /// A ZIP archive of a loose game below `MyGame/`, written to `dir/name`.
    fn zipped_game(dir: &Path, name: &str) -> PathBuf {
        use wolf_host::sideload::test_support::zip;
        let bytes = zip(&[
            (&b"MyGame/Data/BasicData/Game.dat"[..], &b"x"[..], true),
            (b"MyGame/Game.exe", b"MZ", true),
        ]);
        std::fs::create_dir_all(dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn a_missing_game_or_a_folder_with_none_opens_no_export_sheet() {
        let root = scratch("pack-missing");
        let out = root.join("exports");
        let mut shelf = packing_shelf(&root, Vec::new(), &out);
        shelf.handle(LauncherUiEvent::OpenPackage(7));
        assert!(!shelf.screen.package_is_open());
        let not_a_game = root.join("empty");
        std::fs::create_dir_all(&not_a_game).unwrap();
        shelf.games = vec![listed("Empty", &not_a_game, false)];
        shelf.handle(LauncherUiEvent::OpenPackage(0));
        assert!(!shelf.screen.package_is_open());
        // An archive with no game in it says so instead of opening the sheet.
        let bad = root.join("bad.zip");
        std::fs::write(&bad, b"not an archive").unwrap();
        shelf.games = vec![listed("Bad", &bad, true)];
        shelf.handle(LauncherUiEvent::OpenPackage(0));
        assert!(!shelf.screen.package_is_open());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_archive_card_opens_the_export_sheet_and_is_packaged_from_the_archive() {
        let root = scratch("pack-archive-card");
        let out = root.join("exports");
        let archive = zipped_game(&root.join("Games"), "Zipped.zip");
        let templates = root.join("templates");
        std::fs::create_dir_all(&templates).unwrap();
        std::fs::write(
            templates.join(Target::Linux.artifact(Arch::X86_64).unwrap()),
            b"\x7fELF fake",
        )
        .unwrap();
        let mut shelf = packing_shelf(&root, vec![listed("Zipped", &archive, true)], &out);
        shelf.pack_defaults.template_dir = Some(templates);
        assert_eq!(shelf.handle(LauncherUiEvent::OpenPackage(0)), None);
        assert!(shelf.screen.package_is_open());
        assert_eq!(shelf.screen.package_form().game, 0);
        shelf
            .screen
            .set_package_targets(false, true, false, false, false);
        shelf.handle(LauncherUiEvent::RunPackage(0));
        let (state, text) = wait_for_the_export(&mut shelf);
        assert_eq!(state, wolf_host_ui::PackageState::Done, "{text}");
        let built: Vec<_> = std::fs::read_dir(&out).unwrap().flatten().collect();
        assert_eq!(built.len(), 1);
        assert!(built[0].path().join("Game").is_file());
        assert!(built[0].path().join("Data/BasicData/Game.dat").is_file());
        assert!(archive.is_file());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn the_export_sheet_reads_saves_and_packages_the_games_distribution_profile() {
        use wolf_host::pack_config::{PackConfig, PackPreset};
        let root = scratch("pack-profile");
        let game = packable_game(&root, "Profiled");
        let manifest = game.join("easywolf.toml");
        std::fs::write(
            &manifest,
            "preset = \"minimal\"\n[platform.desktop.window]\nfullscreen = true\n",
        )
        .unwrap();
        let mut shelf = packing_shelf(
            &root,
            vec![listed("Profiled", &game, false)],
            &root.join("o"),
        );
        shelf.handle(LauncherUiEvent::OpenPackage(0));
        let opened = shelf.screen.export_profile();
        assert_eq!(
            (opened.preset, opened.fullscreen),
            (PackPreset::Minimal, true)
        );
        assert_eq!(
            shelf.screen.export_profile_status(),
            ("From the game's easywolf.toml.".to_owned(), false)
        );
        // A preset picked brings its own switches; the window stays.
        shelf.handle(LauncherUiEvent::PackagePreset(PackPreset::Kiosk));
        let kiosk = shelf.screen.export_profile();
        assert!(!kiosk.settings_menu && !kiosk.quick_bar && kiosk.fullscreen);
        // "Package" hands the profile to the builds as it stands...
        let form = shelf.screen.package_form();
        let built = shelf.package_request(&form).unwrap().manifest.unwrap();
        assert_eq!(
            built.to_toml(),
            "schema = 1\npreset = \"kiosk\"\n\n[platform.desktop.window]\nfullscreen = true\n\
             window_scale = \"auto\"\nresizable = true\nallow_fullscreen_toggle = true\n"
        );
        // ... and "Save easywolf.toml" writes the same into the game's folder.
        shelf.handle(LauncherUiEvent::SavePackageProfile);
        assert_eq!(std::fs::read_to_string(&manifest).unwrap(), built.to_toml());
        let (status, failed) = shelf.screen.export_profile_status();
        assert!(!failed && status.starts_with("Saved "), "{status}");
        assert_eq!(PackConfig::parse(&built.to_toml()), built);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_game_with_no_manifest_still_packages_with_none_until_the_profile_changes() {
        use wolf_host::pack_config::PackPreset;
        let root = scratch("pack-profile-none");
        let game = packable_game(&root, "Plain");
        let mut shelf = packing_shelf(&root, vec![listed("Plain", &game, false)], &root.join("o"));
        shelf.handle(LauncherUiEvent::OpenPackage(0));
        assert_eq!(
            shelf.screen.export_profile(),
            wolf_host_ui::ExportProfile::default()
        );
        let form = shelf.screen.package_form();
        assert_eq!(shelf.package_request(&form).unwrap().manifest, None);
        shelf.handle(LauncherUiEvent::PackagePreset(PackPreset::Commercial));
        let manifest = shelf.package_request(&form).unwrap().manifest;
        assert_eq!(
            manifest.map(|config| config.to_toml()),
            Some("schema = 1\npreset = \"commercial\"\n".to_owned())
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_archives_profile_is_read_from_it_but_cannot_be_saved_into_it() {
        use wolf_host::sideload::test_support::zip;
        let root = scratch("pack-profile-archive");
        let bytes = zip(&[
            (&b"MyGame/Data/BasicData/Game.dat"[..], &b"x"[..], true),
            (b"MyGame/Game.exe", b"MZ", true),
            (b"MyGame/easywolf.toml", b"preset = \"kiosk\"\n", true),
        ]);
        let archive = root.join("Zipped.zip");
        std::fs::write(&archive, bytes).unwrap();
        let mut shelf = packing_shelf(
            &root,
            vec![listed("Zipped", &archive, true)],
            &root.join("o"),
        );
        shelf.handle(LauncherUiEvent::OpenPackage(0));
        assert_eq!(
            shelf.screen.export_profile().preset,
            wolf_host::pack_config::PackPreset::Kiosk
        );
        shelf.handle(LauncherUiEvent::SavePackageProfile);
        let (status, failed) = shelf.screen.export_profile_status();
        assert!(failed && status.contains("archive"), "{status}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn the_architecture_of_pack_is_the_one_of_the_sheets_request() {
        let root = scratch("pack-arch");
        let game = packable_game(&root, "A");
        let mut shelf = packing_shelf(&root, vec![listed("A", &game, false)], &root.join("o"));
        let form = PackageForm {
            game: 0,
            windows: true,
            out_dir: "/out".to_owned(),
            ..PackageForm::default()
        };
        assert_eq!(shelf.package_request(&form).unwrap().arch, Arch::X86_64);
        shelf.pack_defaults.arch = Arch::Arm64;
        assert_eq!(shelf.package_request(&form).unwrap().arch, Arch::Arm64);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn packaging_with_no_platform_chosen_says_so() {
        let root = scratch("pack-none");
        let game = packable_game(&root, "G");
        let mut shelf = packing_shelf(&root, vec![listed("G", &game, false)], &root.join("o"));
        shelf.handle(LauncherUiEvent::OpenPackage(0));
        shelf
            .screen
            .set_package_targets(false, false, false, false, false);
        shelf.handle(LauncherUiEvent::RunPackage(0));
        let (state, text) = shelf.screen.package_status();
        assert_eq!(state, wolf_host_ui::PackageState::Failed);
        assert!(text.contains("at least one platform"), "{text}");
        assert!(shelf.pack_job.is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn packaging_runs_on_a_worker_and_reports_where_the_build_went() {
        let root = scratch("pack-run");
        let game = packable_game(&root, "Run Game");
        let templates = root.join("templates");
        std::fs::create_dir_all(&templates).unwrap();
        std::fs::write(
            templates.join(Target::Linux.artifact(Arch::X86_64).unwrap()),
            b"\x7fELF fake",
        )
        .unwrap();
        let out = root.join("exports");
        let mut shelf = packing_shelf(&root, vec![listed("Run Game", &game, false)], &out);
        shelf.pack_defaults.template_dir = Some(templates);
        shelf.handle(LauncherUiEvent::OpenPackage(0));
        shelf
            .screen
            .set_package_targets(false, true, false, false, false);
        shelf.handle(LauncherUiEvent::RunPackage(0));
        assert!(shelf.pack_job.is_some(), "the work is on its thread");
        let (state, text) = wait_for_the_export(&mut shelf);
        assert_eq!(state, wolf_host_ui::PackageState::Done, "{text}");
        assert!(text.contains("Linux:"), "{text}");
        assert!(shelf.pack_job.is_none());
        let built: Vec<_> = std::fs::read_dir(&out).unwrap().flatten().collect();
        assert_eq!(built.len(), 1);
        assert!(built[0].path().join("Game").is_file());
        assert_eq!(shelf.pack_out, Some(out));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_failed_target_turns_the_banner_to_a_failure() {
        let root = scratch("pack-fail");
        let game = packable_game(&root, "Fail Game");
        let templates = root.join("templates");
        std::fs::create_dir_all(&templates).unwrap();
        let mut shelf = packing_shelf(
            &root,
            vec![listed("Fail Game", &game, false)],
            &root.join("exports"),
        );
        shelf.pack_defaults.template_dir = Some(templates);
        shelf.handle(LauncherUiEvent::OpenPackage(0));
        shelf.handle(LauncherUiEvent::RunPackage(0));
        let (state, text) = wait_for_the_export(&mut shelf);
        assert_eq!(state, wolf_host_ui::PackageState::Failed);
        assert!(text.contains("Windows failed"), "{text}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn only_an_edited_title_is_sent_to_the_packer() {
        let root = scratch("pack-title");
        let game = packable_game(&root, "T");
        let mut shelf = packing_shelf(&root, vec![listed("T", &game, false)], &root.join("o"));
        let mut form = PackageForm {
            game: 0,
            title: "Same".to_owned(),
            opened_title: "Same".to_owned(),
            windows: true,
            out_dir: "/out".to_owned(),
            ..PackageForm::default()
        };
        assert_eq!(shelf.package_request(&form).unwrap().title, None);
        form.title = "  New Name ".to_owned();
        assert_eq!(
            shelf.package_request(&form).unwrap().title.as_deref(),
            Some("New Name")
        );
        form.android = true;
        form.android_key = " my.pem ".to_owned();
        let request = shelf.package_request(&form).unwrap();
        assert_eq!(request.android_key, Some(PathBuf::from("my.pem")));
        assert_eq!(request.targets, vec![Target::Windows, Target::Android]);
        shelf.pack_defaults.release_tag = Some("v9".to_owned());
        assert_eq!(
            shelf.package_request(&form).unwrap().source,
            Source::Release {
                tag: Some("v9".to_owned())
            }
        );
        form.out_dir = " ".to_owned();
        assert!(shelf.package_request(&form).is_err());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_dropped_game_folder_is_offered_play_or_package() {
        let root = scratch("pack-drop");
        let games_dir = root.join("Games");
        let game = packable_game(&games_dir, "Dropped");
        let mut shelf = packing_shelf(
            &root,
            vec![listed("Dropped", &game, false)],
            &root.join("o"),
        );
        shelf.offer_dropped(&game);
        assert!(shelf.screen.has_dialog());
        // "Package for Platforms..." asks for the export sheet of that game.
        shelf.screen.back();
        assert!(!shelf.screen.has_dialog());
        // A drop that is no folder or archive, or a folder the shelf does not list, offers
        // nothing.
        shelf.offer_dropped(&root.join("nothing.zip"));
        shelf.offer_dropped(&root.join("elsewhere"));
        let note = root.join("note.txt");
        std::fs::write(&note, b"x").unwrap();
        shelf.offer_dropped(&note);
        assert!(!shelf.screen.has_dialog());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_dropped_archive_is_offered_play_or_package_too() {
        let root = scratch("pack-drop-zip");
        let archive = zipped_game(&root.join("Games"), "Dropped.zip");
        let mut shelf = packing_shelf(
            &root,
            vec![listed("Dropped", &archive, true)],
            &root.join("o"),
        );
        shelf.offer_dropped(&archive);
        assert!(shelf.screen.has_dialog());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn pack_with_a_game_and_targets_opens_the_sheet_ready() {
        let root = scratch("pack-cli");
        let game = packable_game(&root, "Cli Game");
        let command = PackCommand {
            game: Some(game),
            targets: Some(vec![Target::Web, Target::Android]),
            out: Some(root.join("o")),
            ..PackCommand::default()
        };
        let shelf = shelf_in(&root).with_pack(command);
        assert!(shelf.screen.package_is_open());
        let form = shelf.screen.package_form();
        assert!(!form.windows && form.web && form.android);
        assert_eq!(form.out_dir, root.join("o").display().to_string());
        // A path that is no game says why instead of opening the sheet.
        let shelf = shelf_in(&root).with_pack(PackCommand {
            game: Some(root.join("nope")),
            ..PackCommand::default()
        });
        assert!(!shelf.screen.package_is_open());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn the_shelf_dismisses_the_export_sheet_with_back() {
        let root = scratch("pack-back");
        let game = packable_game(&root, "B");
        let mut shelf = packing_shelf(&root, vec![listed("B", &game, false)], &root.join("o"));
        shelf.handle(LauncherUiEvent::OpenPackage(0));
        assert!(shelf.screen.back());
        assert!(!shelf.screen.package_is_open());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_game_that_is_not_listed_cannot_be_chosen() {
        let root = scratch("none");
        let mut shelf = shelf_in(&root);
        assert_eq!(shelf.handle(LauncherUiEvent::Launch(3)), None);
        assert_eq!(shelf.handle(LauncherUiEvent::Remove(0)), None);
        assert_eq!(shelf.handle(LauncherUiEvent::AddGameFolder), None);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn the_gear_opens_the_system_settings_over_the_shelf() {
        let root = scratch("gear");
        let mut shelf = shelf_in(&root);
        assert!(!shelf.settings_are_open());
        assert_eq!(shelf.handle(LauncherUiEvent::OpenSettings), None);
        assert!(shelf.settings_are_open());
        assert_eq!(shelf.session.context(), &SettingsContext::System);
        // A second press of the gear leaves the modal as it is.
        assert_eq!(shelf.handle(LauncherUiEvent::OpenSettings), None);
        assert!(shelf.settings_are_open());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn f2_toggles_the_settings_and_an_open_modal_takes_every_key() {
        let root = scratch("f2");
        let mut shelf = shelf_in(&root);
        // Closed, only F2 is the settings' key; the others are the shelf's.
        assert!(!shelf.settings_key(KeyCode::ArrowDown, false));
        assert!(!shelf.settings_key(KeyCode::Escape, false));
        assert!(shelf.settings_key(KeyCode::F2, false));
        assert!(shelf.settings_are_open());
        // Holding F2 repeats the press; the modal stays as the first press left it.
        assert!(shelf.settings_key(KeyCode::F2, true));
        assert!(shelf.settings_are_open());
        // Open, a key the modal does not use is taken all the same: the shelf sees none.
        assert!(shelf.settings_key(KeyCode::KeyQ, false));
        assert!(shelf.settings_key(KeyCode::ArrowDown, false));
        // Back closes it, and F2 opens it again, and closes it.
        assert!(shelf.settings_key(KeyCode::Escape, false));
        assert!(!shelf.settings_are_open());
        assert!(shelf.settings_key(KeyCode::F2, false));
        assert!(shelf.settings_are_open());
        assert!(shelf.settings_key(KeyCode::F2, false));
        assert!(!shelf.settings_are_open());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn export_logs_runs_once_per_press_and_the_modal_shows_where_it_went() {
        let root = scratch("export");
        let (mut shelf, calls) = exporting_shelf(&root);
        shelf.open_settings();
        shelf.session.open_tab(SettingsTab::System);
        shelf
            .session
            .set_presentation(SettingsPresentation::SideDrawer);
        // The whole page in view, so the button is where `modal_spot` says.
        let size = (1280, 4800);
        shelf.session.compose(size.0, size.1, &HudStats::default());
        let (x, y) = shelf
            .session
            .modal_spot(size.0, size.1, ModalSpot::ExportLogs)
            .expect("the Diagnostics card has its button");
        assert_eq!(calls.get(), 0);
        assert!(shelf.modal_press((x, y), size));
        assert!(shelf.modal_release((x, y), size));
        assert_eq!(calls.get(), 1);
        assert_eq!(shelf.session.export_status(), "Saved to ~/easywolf.log");
        assert!(shelf.settings_are_open(), "an export does not close it");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn the_about_section_is_offered_without_buttons_the_desktop_cannot_serve() {
        let root = scratch("about");
        let mut shelf = shelf_in(&root);
        shelf.open_settings();
        shelf.session.open_tab(SettingsTab::System);
        shelf
            .session
            .set_presentation(SettingsPresentation::SideDrawer);
        let size = (1280, 4800);
        shelf.session.compose(size.0, size.1, &HudStats::default());
        // No link is opened and no release is looked up on the desktop: the two buttons are not
        // offered, so pressing where they would be asks for nothing.
        for spot in [ModalSpot::Repository, ModalSpot::CheckUpdates] {
            // A button that is not offered reports the window's corner, which is the backdrop.
            let at = shelf.session.modal_spot(size.0, size.1, spot);
            if let Some((x, y)) = at.filter(|at| *at != (0, 0)) {
                shelf.modal_press((x, y), size);
                shelf.modal_release((x, y), size);
            }
        }
        assert_eq!(shelf.session.take_open_url(), None);
        assert!(!shelf.session.take_update_check());
        // The credits card and the version are part of the page, so the modal draws more than a
        // closed shelf does.
        let mut closed = vec![0; 1280 * 720];
        let mut open = closed.clone();
        let mut other = shelf_in(&root);
        other.render(&mut closed, 1280, 720);
        shelf.render(&mut open, 1280, 720);
        assert_ne!(closed, open);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn what_the_player_changes_in_the_modal_is_written_to_the_settings_file() {
        let root = scratch("save");
        let store = store_in(&root);
        store.save(&wolf_host::PlayerSettings {
            master_volume: 40,
            ..Default::default()
        });
        let mut shelf = shelf_in(&root);
        assert_eq!(shelf.session.settings().master_volume, 40);
        shelf.open_settings();
        shelf.session.open_tab(SettingsTab::Audio);
        // Reset to defaults acts on the tab shown: the master volume goes back to its default.
        assert!(shelf.settings_key(KeyCode::Delete, false));
        let default_volume = wolf_host::PlayerSettings::default().master_volume;
        assert_eq!(store.load().master_volume, default_volume);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_press_that_began_on_the_modal_ends_on_it() {
        let root = scratch("pointer");
        let mut shelf = shelf_in(&root);
        let size = (1280, 720);
        // Nothing is the modal's while it is closed.
        assert!(!shelf.modal_press((10, 10), size));
        assert!(!shelf.modal_release((10, 10), size));
        assert!(!shelf.settings_have_the_pointer());
        shelf.open_settings();
        assert!(shelf.settings_have_the_pointer());
        assert!(shelf.modal_press((10, 10), size));
        shelf.session.close();
        assert!(!shelf.settings_are_open());
        assert!(
            shelf.settings_have_the_pointer(),
            "the release is still its"
        );
        assert!(shelf.modal_release((10, 10), size));
        assert!(!shelf.settings_have_the_pointer());
        let _ = std::fs::remove_dir_all(root);
    }
}
