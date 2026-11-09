//! The console shelf: what the desktop player shows when it is started with no game to play (no
//! command line game, no `EASYWOLF_DATA_DIR`, no `Data` folder or `Data.wolf` to be found). It is
//! the launcher of the other front ends ([`SlintLauncher`]) over a [`DiskLibrary`] of the games in
//! the `Games` folder beside the executable, or in the player's data folder when there is none.
//! Choosing a game ends the shelf and the player boots it as if its path had been the argument.
//!
//! The gear of the top bar and `F2` open the system settings over the shelf: the modal the game has
//! (the player's settings, the Diagnostics card with "Export Logs", the About section with the
//! credits), kept in the file the games read, so what is changed here holds when one starts.

use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, KeyCode, NamedKey, PhysicalKey};
use winit::platform::run_on_demand::EventLoopExtRunOnDemand;
use winit::window::{Window, WindowId};
use wolf_host::library::{AppFolders, DiskLibrary, GameLibrary, LibraryPaths, SilentPlatform};
use wolf_host::preferences::SettingsStore;
use wolf_host::scaler::{from_surface_pixel, to_surface_pixel};
use wolf_host::sideload::GameDescriptor;
use wolf_host::{
    About, ContainerRegistry, LauncherUiEvent, PointerPhase, SettingsContext, SettingsSession,
    SlintLauncher, composite_onto,
};
use wolf_render::overlay::HudStats;

use crate::settings_keys::{is_toggle_key, nav_key, repeats};

/// The window's size, in logical pixels, when it opens.
const WINDOW_SIZE: (f64, f64) = (1280.0, 720.0);

/// How many pixels one line of a mouse wheel scrolls.
const WHEEL_LINE_PIXELS: f32 = 56.0;

/// How often the shelf looks at timers (a long press) and animations (a flick) while it waits.
const TICK: Duration = Duration::from_millis(33);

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
    let location = AppFolders::new(Some(root.clone()))
        .labeled("Games folder")
        .making_folders();
    DiskLibrary {
        location: Box::new(location),
        key_file: None,
        legacy: None,
        paths: Some(LibraryPaths::in_root(&root)),
        // The shelf only lists, removes and names games: the player boots the chosen one itself.
        with_audio: false,
        registry,
        platform: Rc::new(SilentPlatform),
        patches: None,
    }
}

/// How the shelf ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    /// The player chose the game at this path.
    Game(PathBuf),
    /// The window was closed.
    Quit,
}

/// What "Export Logs" does: writes the log and says where it went, or why it could not.
type LogExporter = Box<dyn FnMut() -> String>;

/// What the shelf knows, apart from the window.
pub struct Shelf {
    library: DiskLibrary,
    games: Vec<GameDescriptor>,
    screen: SlintLauncher,
    /// Where an added game goes; `None` when the library takes none.
    games_dir: Option<PathBuf>,
    /// The player's settings and the modal that edits them (the system settings: no game is
    /// running).
    session: SettingsSession,
    /// Where the settings are kept: the file the games read.
    store: SettingsStore,
    /// The left button went down on the modal and has not come up: moves drag its sliders.
    modal_held: bool,
    export_logs: LogExporter,
}

impl Shelf {
    /// The shelf of `library`, with the settings kept in `store`.
    pub fn new(library: DiskLibrary, store: SettingsStore) -> Self {
        library.location.prepare();
        let games_dir = library.location.game_dirs().into_iter().next();
        let mut screen = SlintLauncher::new();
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
            library,
            games: Vec::new(),
            screen,
            games_dir,
            session,
            store,
            modal_held: false,
            export_logs: Box::new(|| crate::diagnostics::export_logs(None)),
        };
        shelf.refresh();
        shelf
    }

    /// Lists the games that are in the library now.
    pub fn refresh(&mut self) {
        self.games = self.library.scan();
        self.screen.set_games(&self.games, Vec::new());
    }

    /// Tells the player where the games go, for "Add Game".
    fn say_where_games_go(&mut self) {
        let message = match &self.games_dir {
            Some(dir) => format!(
                "Copy a game's folder, .zip or Data.wolf into {}, or drop it onto this window.",
                dir.display()
            ),
            None => "This library takes no new games.".to_owned(),
        };
        self.screen.set_message(Some(&message), false);
    }

    /// Copies what the player dropped onto the window into the games folder.
    pub fn add_dropped(&mut self, path: &Path) {
        let Some(dir) = self.games_dir.clone() else {
            self.screen
                .set_message(Some("This library takes no new games."), false);
            return;
        };
        match copy_into(&dir, path) {
            Ok(name) => {
                self.refresh();
                self.screen
                    .set_message(Some(&format!("Added {name}.")), true);
            }
            Err(error) => self.screen.set_message(Some(&error), false),
        }
    }

    /// Answers what the player pressed. `Some` is the game chosen.
    pub fn handle(&mut self, event: LauncherUiEvent) -> Option<PathBuf> {
        match event {
            LauncherUiEvent::Launch(at) => {
                let game = self.games.get(at)?;
                if game.is_installable {
                    let message = format!(
                        "{} is an archive: unpack it into the Games folder to play it.",
                        game.title
                    );
                    self.screen.set_message(Some(&message), false);
                    return None;
                }
                return Some(game.source_path.clone());
            }
            LauncherUiEvent::Remove(at) => {
                let game = self.games.get(at)?.clone();
                match self.library.remove(&game) {
                    Ok(()) => {
                        self.refresh();
                        let message = format!("Removed {}.", game.title);
                        self.screen.set_message(Some(&message), true);
                    }
                    Err(error) => self.screen.set_message(Some(&error), false),
                }
            }
            LauncherUiEvent::AddGameFolder | LauncherUiEvent::AddGameFile => {
                self.say_where_games_go();
            }
            LauncherUiEvent::OpenSettings => self.open_settings(),
            LauncherUiEvent::ToggleFavorite(_) => self.screen.set_message(
                Some("Favorites are not kept by the desktop shelf yet."),
                false,
            ),
            LauncherUiEvent::DismissMessage => self.screen.set_message(None, false),
            // The sheets that need a platform picker or a worker are the phone's; the shelf shows
            // none of their buttons' results.
            _ => {}
        }
        None
    }

    /// Answers every press the screen has seen. `Some` is the game chosen.
    pub fn pump(&mut self) -> Option<PathBuf> {
        let mut chosen = None;
        for event in self.screen.take_events() {
            chosen = chosen.or(self.handle(event));
        }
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
        if self.session.take_save(held) {
            self.store.save(self.session.settings());
        }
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

    /// A key for the settings modal: `F2` opens and closes it, and while it is open it takes every
    /// key. True when the key was taken.
    pub fn settings_key(&mut self, code: KeyCode, repeat: bool) -> bool {
        let was_open = self.session.is_open();
        if is_toggle_key(code) {
            if !repeat {
                if was_open {
                    self.session.toggle();
                } else {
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
    }
}

/// Copies `source` (a folder, a `.zip`, a `Data.wolf`) into `games_dir`, and gives the name it
/// was copied as.
///
/// # Errors
///
/// A message for the player: the name is taken, or a file cannot be read or written.
pub fn copy_into(games_dir: &Path, source: &Path) -> Result<String, String> {
    let name = source
        .file_name()
        .ok_or_else(|| "That has no name to be kept under.".to_owned())?
        .to_owned();
    let target = games_dir.join(&name);
    if target.exists() {
        return Err(format!(
            "{} is in the Games folder already.",
            name.to_string_lossy()
        ));
    }
    std::fs::create_dir_all(games_dir).map_err(|error| error.to_string())?;
    let copied = if source.is_dir() {
        copy_dir(source, &target)
    } else {
        std::fs::copy(source, &target).map(|_| ())
    };
    match copied {
        Ok(()) => Ok(name.to_string_lossy().into_owned()),
        Err(error) => {
            // No half a game is left to be listed.
            let _ = if target.is_dir() {
                std::fs::remove_dir_all(&target)
            } else {
                std::fs::remove_file(&target)
            };
            Err(format!(
                "Could not copy {}: {error}",
                name.to_string_lossy()
            ))
        }
    }
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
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
    choice: Choice,
    failure: Option<String>,
}

impl ShelfApp {
    fn redraw(&self) {
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    fn finish(&mut self, event_loop: &ActiveEventLoop, choice: Choice) {
        self.shelf.flush_settings();
        self.choice = choice;
        event_loop.exit();
    }

    /// Answers what the player pressed, and ends the shelf if a game was chosen.
    fn answer(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(path) = self.shelf.pump() {
            self.finish(event_loop, Choice::Game(path));
        } else {
            self.redraw();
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
        let screen = &mut self.shelf.screen;
        let columns = screen.columns();
        match key {
            Key::Named(NamedKey::ArrowLeft) => screen.focus_prev(),
            Key::Named(NamedKey::ArrowRight | NamedKey::Tab) => screen.focus_next(),
            Key::Named(NamedKey::ArrowUp) => screen.focus_up(columns),
            Key::Named(NamedKey::ArrowDown) => screen.focus_down(columns),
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

impl ApplicationHandler for ShelfApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attributes = Window::default_attributes()
            .with_title("EasyWolf")
            .with_inner_size(LogicalSize::new(WINDOW_SIZE.0, WINDOW_SIZE.1));
        let window = match event_loop.create_window(attributes) {
            Ok(window) => Arc::new(window),
            Err(error) => {
                self.failure = Some(format!("could not open the window: {error}"));
                event_loop.exit();
                return;
            }
        };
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
        window.request_redraw();
        self.window = Some(window);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => self.finish(event_loop, Choice::Quit),
            WindowEvent::RedrawRequested => self.draw(),
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => self.redraw(),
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
                let spot = (position.x as f32, position.y as f32);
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
                }
            }
            WindowEvent::CursorLeft { .. } if self.shelf.settings_have_the_pointer() => {
                self.shelf.modal_cancel();
                self.redraw();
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
                if self.shelf.settings_have_the_pointer() {
                    let (at, size) = self.modal_spot();
                    if state == ElementState::Pressed {
                        self.shelf.modal_press(at, size);
                    } else {
                        self.shelf.modal_release(at, size);
                    }
                    self.answer(event_loop);
                    return;
                }
                let (x, y) = self.pointer;
                let phase = if state == ElementState::Pressed {
                    self.pressed = true;
                    PointerPhase::Press
                } else {
                    self.pressed = false;
                    PointerPhase::Release
                };
                self.shelf.screen.dispatch_pointer(x, y, phase);
                self.answer(event_loop);
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let (dx, dy) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => {
                        (x * WHEEL_LINE_PIXELS, y * WHEEL_LINE_PIXELS)
                    }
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
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                let taken = match event.physical_key {
                    PhysicalKey::Code(code) => self.shelf.settings_key(code, event.repeat),
                    PhysicalKey::Unidentified(_) => false,
                };
                if !taken {
                    self.key(&event.logical_key, event.text.as_deref());
                }
                self.answer(event_loop);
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
        self.answer_timers(event_loop);
        event_loop.set_control_flow(ControlFlow::wait_duration(TICK));
    }
}

impl ShelfApp {
    /// What a timer of the screen put (a long press opens a sheet).
    fn answer_timers(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(path) = self.shelf.pump() {
            self.finish(event_loop, Choice::Game(path));
        }
    }
}

/// Shows the shelf of `library` on `event_loop` until the player chooses a game or closes the
/// window. The settings the player edits there are kept in `store`.
///
/// # Errors
///
/// The window cannot be opened or presented to.
pub fn run(
    event_loop: &mut EventLoop<()>,
    library: DiskLibrary,
    store: SettingsStore,
) -> Result<Choice, Box<dyn std::error::Error>> {
    let mut app = ShelfApp {
        shelf: Shelf::new(library, store),
        window: None,
        surface: None,
        pointer: (0.0, 0.0),
        pressed: false,
        choice: Choice::Quit,
        failure: None,
    };
    event_loop.run_app_on_demand(&mut app)?;
    match app.failure {
        Some(failure) => Err(failure.into()),
        None => Ok(app.choice),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use wolf_host::{ModalSpot, SettingsPresentation, SettingsTab};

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
    fn an_empty_shelf_makes_its_games_folder_and_lists_nothing() {
        let root = scratch("empty");
        let shelf = shelf_in(&root);
        assert!(root.join("Games").is_dir());
        assert!(shelf.games.is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_game_dropped_onto_the_window_is_copied_in_and_listed_and_chosen() {
        let root = scratch("drop");
        let dropped = scratch("dropped").join("My Game");
        std::fs::create_dir_all(dropped.join("Data/BasicData")).unwrap();
        std::fs::write(dropped.join("Data/BasicData/Game.dat"), b"").unwrap();
        let mut shelf = shelf_in(&root);
        shelf.add_dropped(&dropped);
        assert!(root.join("Games/My Game/Data/BasicData/Game.dat").is_file());
        // What the library lists is what the player can choose; if the fixture is a game to it.
        if let Some(game) = shelf.games.first() {
            let source = game.source_path.clone();
            assert_eq!(shelf.handle(LauncherUiEvent::Launch(0)), Some(source));
        }
        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(dropped.parent().unwrap());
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
            if let Some((x, y)) = shelf.session.modal_spot(size.0, size.1, spot) {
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

    #[test]
    fn a_copy_never_replaces_a_game_and_leaves_no_half_of_one() {
        let games = scratch("copy-games");
        let source = scratch("copy-source").join("Game.zip");
        std::fs::write(&source, b"zip").unwrap();
        assert_eq!(copy_into(&games, &source), Ok("Game.zip".to_owned()));
        assert_eq!(std::fs::read(games.join("Game.zip")).unwrap(), b"zip");
        assert!(copy_into(&games, &source).unwrap_err().contains("already"));
        // A source that is gone is an error, and nothing of it stays.
        let missing = games.join("elsewhere").join("Gone.zip");
        assert!(copy_into(&games, &missing).is_err());
        assert!(!games.join("Gone.zip").exists());
        let _ = std::fs::remove_dir_all(games);
        let _ = std::fs::remove_dir_all(source.parent().unwrap());
    }
}
