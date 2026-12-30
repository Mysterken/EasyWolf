//! The library appears from what was remembered, however many games it holds, and then shows
//! what a check in the background finds.
//!
//! The timing is run by hand: `EASYWOLF_TIMING_GAME=<game folder> just t wolf-android --release
//! -E 'test(library_timing)' --run-ignored all --no-capture`. It opens no window.

use super::*;
use crate::library::{DiskLibrary, GameLibrary, Session};
use pretty_assertions::assert_eq;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};
use wolf_host::library::{CheckJob, Checked, LibraryPaths, SharedFolderState, Shelved};
use wolf_host::sideload::GameDescriptor;

/// The screen of the phone the targets are set on.
const SIZE: (u32, u32) = (1220, 2712);

/// A folder of its own, removed afterwards.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("ew-start-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Games")).unwrap();
        Self(dir)
    }

    fn game(&self, name: &str) -> PathBuf {
        let root = self.0.join("Games").join(name);
        let basic = root.join("Data/BasicData");
        std::fs::create_dir_all(&basic).unwrap();
        let game_dat = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../wolf-parsers/tests/fixtures/blank_project/Data/BasicData/Game.dat");
        std::fs::copy(game_dat, basic.join("Game.dat")).unwrap();
        std::fs::write(root.join("Game.exe"), b"MZ").unwrap();
        root
    }

    fn list_file(&self) -> PathBuf {
        LibraryPaths::in_root(&self.0.join("internal"))
            .state_dir
            .join("library_list.bin")
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn library(root: &Path) -> DiskLibrary {
    DiskLibrary {
        location: Box::new(crate::location::AppFolders::new(Some(root.to_path_buf()))),
        legacy: None,
        key_file: None,
        paths: Some(LibraryPaths::in_root(&root.join("internal"))),
        with_audio: false,
        registry: std::rc::Rc::default(),
        platform: std::rc::Rc::new(wolf_host::library::SilentPlatform),
        patches: None,
    }
}

/// The library with its check held back: nothing reads the games behind the app's thread.
struct Unchecked(DiskLibrary, Vec<Sender<Checked>>);

impl GameLibrary for Unchecked {
    fn scan(&mut self) -> Vec<GameDescriptor> {
        self.0.scan()
    }
    fn start(&mut self, game: &GameDescriptor) -> Result<Session, String> {
        self.0.start(game)
    }
    fn remembered(&mut self) -> Option<Shelved> {
        self.0.remembered()
    }
    fn remember(&mut self, list: &Shelved) {
        self.0.remember(list);
    }
    fn update_known(&mut self, list: &mut Shelved) {
        self.0.update_known(list);
    }
    fn begin_check(&mut self) -> Option<CheckJob> {
        let (sender, receiver) = std::sync::mpsc::channel();
        self.1.push(sender);
        Some(CheckJob::new(receiver))
    }
    fn state(&self) -> Option<wolf_host::library::LibraryState> {
        self.0.state()
    }
    fn saves(&self) -> Option<wolf_host::saves::SaveStore> {
        self.0.saves()
    }
    fn shared_folder(&self) -> SharedFolderState {
        self.0.shared_folder()
    }
    fn describe_location(&self) -> Option<String> {
        self.0.describe_location()
    }
}

fn draw(app: &mut MobileApp) {
    let mut pixels = vec![0u32; SIZE.0 as usize * SIZE.1 as usize];
    let Mode::Launcher(scene) = &mut app.mode else {
        panic!("the library is not up");
    };
    scene.draw(&mut pixels, SIZE.0, SIZE.1);
}

/// One start as the device makes it, up to the first picture: the app is built, then resumed
/// and drawn.
fn start(library: Box<dyn GameLibrary>) -> MobileApp {
    let mut app = MobileApp::launcher(library);
    app.on_resize(PhysicalSize::new(SIZE.0, SIZE.1));
    app.list_after_return();
    draw(&mut app);
    app
}

fn checked(app: &mut MobileApp) {
    let until = Instant::now() + Duration::from_secs(60);
    while app.check.is_some() || app.checked.is_some() {
        assert!(Instant::now() < until, "the check never ended");
        app.tick(Instant::now());
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn names(app: &MobileApp) -> Vec<String> {
    let mut names: Vec<String> = app
        .scene()
        .unwrap()
        .games()
        .iter()
        .map(|game| {
            game.source_path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

/// How many file operations this process has made; `None` where the system does not say.
#[cfg(not(windows))]
fn file_operations() -> Option<u64> {
    // Reads and writes; opening and listing are not counted here.
    let counters = std::fs::read_to_string("/proc/self/io").ok()?;
    let made = counters
        .lines()
        .filter(|line| line.starts_with("syscr:") || line.starts_with("syscw:"))
        .filter_map(|line| line.split_whitespace().nth(1)?.parse::<u64>().ok())
        .sum();
    Some(made)
}

/// How many file operations this process has made.
#[cfg(windows)]
#[allow(unsafe_code)] // The system's counter is the one count that nothing can go around.
fn file_operations() -> Option<u64> {
    /// `IO_COUNTERS`: read, write and other operations, then the bytes of each.
    #[repr(C)]
    #[derive(Default)]
    struct Counters([u64; 6]);
    #[link(name = "kernel32")]
    unsafe extern "system" {
        safe fn GetCurrentProcess() -> isize;
        fn GetProcessIoCounters(process: isize, counters: *mut Counters) -> i32;
    }
    let mut counters = Counters::default();
    // SAFETY: the pointer is to a live value of the size and layout the system writes.
    let done = unsafe { GetProcessIoCounters(GetCurrentProcess(), &mut counters) };
    assert_ne!(done, 0, "the counters cannot be read");
    Some(counters.0[..3].iter().sum())
}

/// The file operations of a start, up to the first picture, with `games` entries; with the
/// list of the time before kept or not.
fn operations_of_a_start(games: usize, remembered: bool) -> Option<u64> {
    let dir = Dir::new(&format!("count-{games}-{remembered}"));
    for at in 0..games {
        dir.game(&format!("game-{at:03}"));
    }
    drop(start(Box::new(Unchecked(library(&dir.0), Vec::new()))));
    if !remembered {
        std::fs::remove_file(dir.list_file()).unwrap();
    }
    let before = file_operations()?;
    let app = start(Box::new(Unchecked(library(&dir.0), Vec::new())));
    let made = file_operations()? - before;
    assert_eq!(app.scene().unwrap().games().len(), games);
    Some(made)
}

/// Runs the test `name` of this module again in a process of its own, where no other test's
/// file operations are counted with its, and passes on whether it passed. `false` in that
/// process, which has the test itself to run.
fn run_alone(name: &str) -> bool {
    const ALONE: &str = "EASYWOLF_TEST_ALONE";
    if std::env::var_os(ALONE).is_some() {
        return false;
    }
    let (_, module) = module_path!()
        .split_once("::")
        .expect("a module of the crate");
    let output = std::process::Command::new(std::env::current_exe().expect("the test program"))
        .args([&format!("{module}::{name}"), "--exact", "--nocapture"])
        .env(ALONE, "1")
        .output()
        .expect("the test program runs");
    let said = String::from_utf8_lossy(&output.stdout);
    // A name that matches nothing would pass with no test run.
    assert!(
        output.status.success() && said.contains("1 passed"),
        "{said}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    true
}

#[test]
fn the_first_picture_takes_no_more_file_operations_with_more_games() {
    if run_alone("the_first_picture_takes_no_more_file_operations_with_more_games") {
        return;
    }
    let (Some(few), Some(many)) = (
        operations_of_a_start(2, true),
        operations_of_a_start(60, true),
    ) else {
        // Windows and Linux, where the tests run, both count.
        if cfg!(any(windows, target_os = "linux")) {
            panic!("the file operations could not be counted");
        }
        return;
    };
    // A longer list may take a few more reads; not one per game.
    assert!(many < few + 20, "2 games: {few}, 60 games: {many}");
    // The count does see the games being read, when there is nothing to go by.
    let read = operations_of_a_start(60, false).unwrap();
    assert!(read > few + 60, "2 games: {few}, 60 read: {read}");
}

#[test]
fn what_changed_while_away_arrives_with_the_check() {
    let dir = Dir::new("changes");
    let kept = dir.game("kept");
    let removed = dir.game("removed");
    let renamed = dir.game("old-name");
    drop(start(Box::new(library(&dir.0))));

    std::fs::remove_dir_all(removed).unwrap();
    std::fs::rename(renamed, dir.0.join("Games/new-name")).unwrap();
    dir.game("added");
    std::fs::write(kept.join("Game.ico"), [1, 2, 3]).unwrap();

    let mut app = MobileApp::launcher(Box::new(library(&dir.0)));
    // At once: what is gone is not offered, and nothing has been read again.
    assert_eq!(names(&app), ["kept"]);
    checked(&mut app);
    assert_eq!(names(&app), ["added", "kept", "new-name"]);
    let games = app.scene().unwrap().games();
    let kept = games.iter().find(|game| game.slug == "kept").unwrap();
    assert_eq!(kept.icon.as_deref(), Some([1, 2, 3].as_slice()));

    // The next start shows what the check found.
    drop(app);
    let app = MobileApp::launcher(Box::new(library(&dir.0)));
    assert_eq!(names(&app), ["added", "kept", "new-name"]);
}

#[test]
fn a_damaged_list_means_the_games_are_read() {
    let dir = Dir::new("damaged");
    dir.game("one");
    drop(start(Box::new(library(&dir.0))));
    dir.game("two");
    std::fs::write(dir.list_file(), b"not a list").unwrap();
    let app = MobileApp::launcher(Box::new(library(&dir.0)));
    assert_eq!(names(&app), ["one", "two"]);
}

#[test]
fn the_check_keeps_the_focus_and_the_marks_and_waits_for_a_sheet() {
    let dir = Dir::new("marks");
    for name in ["bb", "cc", "dd"] {
        dir.game(name);
    }
    let settings = dir.0.join("settings.ini");
    let fonts = dir.0.join("Soundfonts");
    let focused = |app: &MobileApp| {
        let scene = app.scene().unwrap();
        let at = scene.focused_game().expect("a card has the focus");
        scene.games()[at].slug.clone()
    };
    let mut app = start(Box::new(library(&dir.0)));
    app.set_settings(settings.clone(), fonts.clone());
    let at = app
        .scene()
        .unwrap()
        .games()
        .iter()
        .position(|game| game.slug == "cc")
        .unwrap();
    app.toggle_favorite(at);
    drop(app);

    // A game that sorts before the others appears.
    dir.game("aa");
    let mut app = MobileApp::launcher(Box::new(library(&dir.0)));
    app.set_settings(settings, fonts);
    app.on_resize(PhysicalSize::new(SIZE.0, SIZE.1));
    let Mode::Launcher(scene) = &mut app.mode else {
        panic!("the library is not up");
    };
    scene.move_focus(1, 0);
    let chosen = focused(&app);
    let Mode::Launcher(scene) = &mut app.mode else {
        panic!("the library is not up");
    };
    scene.ask_shared_folder(Path::new("games"));
    let until = Instant::now() + Duration::from_secs(60);
    while app.check.is_some() {
        assert!(Instant::now() < until, "the check never ended");
        app.tick(Instant::now());
        std::thread::sleep(Duration::from_millis(1));
    }
    app.tick(Instant::now());
    assert_eq!(names(&app), ["bb", "cc", "dd"], "not under an open sheet");

    let Mode::Launcher(scene) = &mut app.mode else {
        panic!("the library is not up");
    };
    scene.back();
    checked(&mut app);
    assert_eq!(names(&app), ["aa", "bb", "cc", "dd"]);
    assert_eq!(focused(&app), chosen);
    let games = app.scene().unwrap().games();
    let marked: Vec<&str> = games
        .iter()
        .filter(|game| game.is_favorite)
        .map(|game| game.slug.as_str())
        .collect();
    assert_eq!(marked, ["cc"]);
}

/// `count` game folders made from the one at `game` (its executable and its `Game.dat`).
fn fill(games: &Path, game: &Path, count: usize) {
    for at in 0..count {
        let root = games.join(format!("zz-filler-{at:03}"));
        let basic = root.join("Data/BasicData");
        std::fs::create_dir_all(&basic).unwrap();
        std::fs::copy(game.join("Data/BasicData/Game.dat"), basic.join("Game.dat")).unwrap();
        std::fs::copy(game.join("Game.exe"), root.join("Game.exe")).unwrap();
    }
}

/// The file operations up to the first picture of a later start, in words.
fn operations_of_first_picture(root: &Path) -> String {
    let before = file_operations();
    drop(start(Box::new(Unchecked(library(root), Vec::new()))));
    before
        .zip(file_operations())
        .map_or_else(String::new, |(before, after)| {
            format!("{} file operations", after - before)
        })
}

fn timed(root: &Path) -> String {
    let began = Instant::now();
    let mut app = start(Box::new(library(root)));
    let first = began.elapsed().as_millis();
    checked(&mut app);
    draw(&mut app);
    let complete = began.elapsed().as_millis();
    let operations = operations_of_first_picture(root);
    let entries = app.scene().unwrap().games().len();
    let size = std::fs::metadata(
        LibraryPaths::in_root(&root.join("internal"))
            .state_dir
            .join("library_list.bin"),
    )
    .map_or(0, |file| file.len());
    format!(
        "{entries:>3} entries: first picture {first} ms, checked list {complete} ms, list file {size} B, {operations}"
    )
}

#[test]
#[ignore = "a timing run by hand, needs EASYWOLF_TIMING_GAME"]
fn library_timing() {
    let game = PathBuf::from(std::env::var("EASYWOLF_TIMING_GAME").expect("EASYWOLF_TIMING_GAME"));
    for count in [2, 42, 200] {
        let dir = Dir::new(&format!("timing-{count}"));
        fill(&dir.0.join("Games"), &game, count);
        println!("first start  {}", timed(&dir.0));
        for _ in 0..3 {
            println!("later start  {}", timed(&dir.0));
        }
    }
}
