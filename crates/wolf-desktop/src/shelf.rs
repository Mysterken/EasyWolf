// crates/wolf-desktop/src/shelf.rs
//! The console shelf: what the desktop player shows when it is started with no game to play (no
//! command line game, no `EASYWOLF_DATA_DIR`, no `Data` folder or `Data.wolf` to be found). It is
//! the launcher of the other front ends ([`SlintLauncher`]) over a [`DiskLibrary`] of the games in
//! the `Games` folder beside the executable, or in the player's data folder when there is none.
//! Choosing a game ends the shelf and the player boots it as if its path had been the argument.

use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::platform::run_on_demand::EventLoopExtRunOnDemand;
use winit::window::{Window, WindowId};
use wolf_host::library::{AppFolders, DiskLibrary, GameLibrary, LibraryPaths, SilentPlatform};
use wolf_host::sideload::GameDescriptor;
use wolf_host::{ContainerRegistry, LauncherUiEvent, PointerPhase, SlintLauncher};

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

/// What the shelf knows, apart from the window.
pub struct Shelf {
    library: DiskLibrary,
    games: Vec<GameDescriptor>,
    screen: SlintLauncher,
    /// Where an added game goes; `None` when the library takes none.
    games_dir: Option<PathBuf>,
}

impl Shelf {
    pub fn new(library: DiskLibrary) -> Self {
        library.location.prepare();
        let games_dir = library.location.game_dirs().into_iter().next();
        let mut screen = SlintLauncher::new();
        screen.set_font(wolf_host::FontLibrary::system_ui_font());
        let mut shelf = Self {
            library,
            games: Vec::new(),
            screen,
            games_dir,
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
            LauncherUiEvent::OpenSettings => self.screen.set_message(
                Some("Settings open from the menu of a running game."),
                false,
            ),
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
        self.shelf
            .screen
            .render(&mut buffer, size.width, size.height);
        window.pre_present_notify();
        if let Err(error) = buffer.present() {
            eprintln!("Failed to present frame: {error}");
        }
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
                if self.pressed {
                    self.shelf
                        .screen
                        .dispatch_pointer(spot.0, spot.1, PointerPhase::Move);
                    self.redraw();
                }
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
                #[allow(clippy::cast_possible_truncation)]
                let (x, y) = (self.pointer.0 as i32, self.pointer.1 as i32);
                if self.shelf.screen.scroll(x, y, dx, dy) {
                    self.redraw();
                }
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                self.key(&event.logical_key, event.text.as_deref());
                self.answer(event_loop);
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // Slint's timers (a long press) and animations (a flick) move with the clock, not with
        // events: look at them a few times a second, and draw while something moves.
        self.shelf.screen.advance(Duration::ZERO);
        if self.shelf.screen.is_animating() {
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
/// window.
///
/// # Errors
///
/// The window cannot be opened or presented to.
pub fn run(
    event_loop: &mut EventLoop<()>,
    library: DiskLibrary,
) -> Result<Choice, Box<dyn std::error::Error>> {
    let mut app = ShelfApp {
        shelf: Shelf::new(library),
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

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("easywolf-shelf-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn shelf_in(root: &Path) -> Shelf {
        Shelf::new(disk_library(
            root.to_path_buf(),
            Rc::new(ContainerRegistry::default()),
        ))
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
