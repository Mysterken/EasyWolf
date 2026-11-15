// crates/wolf-desktop/src/pack.rs
//! `--pack`: turns a WOLF RPG game folder into standalone builds (Windows, Linux, macOS, Android,
//! Web) by repacking the released `EASYWolf` runtimes with [`wolf_packer`]. The command line runs it
//! headlessly ([`run_cli`]); the shelf's Export sheet runs it on a worker thread ([`spawn`]).

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

use wolf_packer::apk;
use wolf_packer::desktop;
use wolf_packer::discovery::Game;
use wolf_packer::sign::{CREATOR_KEY_FILE, SigningKey};
use wolf_packer::web;

use crate::templates::{Fetch, Http, Offline, Source, Templates};

/// A platform a game can be packaged for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Target {
    /// `Game.exe` (the 64-bit Windows runtime with the game's icon) beside the game's files.
    Windows,
    /// `Game` and a `.desktop` entry beside the game's files.
    Linux,
    /// A `<Title>.app` bundle.
    MacOs,
    /// A signed `.apk` with the game inside.
    Android,
    /// A static site (a PWA) that boots the game by itself.
    Web,
}

impl Target {
    /// Every target, in the order the sheet lists them.
    pub const ALL: [Self; 5] = [
        Self::Windows,
        Self::Linux,
        Self::MacOs,
        Self::Android,
        Self::Web,
    ];

    /// The spelling of `--targets`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::Linux => "linux",
            Self::MacOs => "macos",
            Self::Android => "android",
            Self::Web => "web",
        }
    }

    /// What the player is told.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Windows => "Windows",
            Self::Linux => "Linux",
            Self::MacOs => "macOS",
            Self::Android => "Android",
            Self::Web => "Web",
        }
    }

    /// The release file this target is made from.
    pub const fn artifact(self) -> &'static str {
        match self {
            Self::Windows => "easywolf-windows-x86_64.exe",
            Self::Linux => "easywolf-linux-x86_64",
            Self::MacOs => "easywolf-macos-universal.zip",
            Self::Android => "easywolf-android.apk",
            Self::Web => "easywolf-web.zip",
        }
    }
}

/// The release file of the macOS runtime as a bare binary, which a template folder may hold
/// instead of the zip.
const MACOS_BINARY: &str = "easywolf-macos-universal";

/// `text` (`windows,linux`, or `all`) as targets, in the order of [`Target::ALL`], each once.
///
/// # Errors
/// A sentence naming the spelling that is none.
pub fn parse_targets(text: &str) -> Result<Vec<Target>, String> {
    let mut wanted = Vec::new();
    for part in text
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
    {
        if part.eq_ignore_ascii_case("all") {
            wanted.extend(Target::ALL);
            continue;
        }
        let target = Target::ALL
            .into_iter()
            .find(|target| target.name().eq_ignore_ascii_case(part))
            .ok_or_else(|| {
                format!("\"{part}\" is not a target (windows, linux, macos, android, web, all)")
            })?;
        wanted.push(target);
    }
    if wanted.is_empty() {
        return Err("no target named (windows, linux, macos, android, web, all)".to_owned());
    }
    Ok(Target::ALL
        .into_iter()
        .filter(|target| wanted.contains(target))
        .collect())
}

/// How hard the release's assets are recompressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Compress {
    /// The original files (the fastest).
    #[default]
    None,
    /// Lossless PNG.
    Lossless,
    /// Lossless PNG and Vorbis.
    Balanced,
    /// 8-bit PNG.
    Lossy,
}

/// What a packaging run is asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackRequest {
    /// The game's folder.
    pub game: PathBuf,
    /// The title to give it, when it is not the game's own.
    pub title: Option<String>,
    /// The platforms.
    pub targets: Vec<Target>,
    /// Where the builds go.
    pub out: PathBuf,
    /// The compression profile.
    pub compress: Compress,
    /// Where the templates come from.
    pub source: Source,
    /// The Android signing key (PEM) of the creator's own; `None` for the automatic creator key.
    pub android_key: Option<PathBuf>,
    /// Where the automatic creator key is kept (`creator-signing.pem`).
    pub creator_key: Option<PathBuf>,
}

/// What a run made.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    /// What was made: the target and its output path.
    pub done: Vec<(Target, PathBuf)>,
    /// The targets that failed, and why.
    pub failed: Vec<(Target, String)>,
    /// Things the creator should know.
    pub notes: Vec<String>,
}

impl Outcome {
    /// One line for a banner: what was made and what failed.
    pub fn summary(&self) -> String {
        let mut lines: Vec<String> = self
            .done
            .iter()
            .map(|(target, path)| format!("{}: {}", target.label(), path.display()))
            .collect();
        lines.extend(
            self.failed
                .iter()
                .map(|(target, error)| format!("{} failed: {error}", target.label())),
        );
        lines.extend(self.notes.iter().cloned());
        lines.join("\n")
    }
}

/// What the sheet shows of a game before it is packaged.
#[derive(Debug, Clone)]
pub struct GameInfo {
    /// The game's own title.
    pub title: String,
    /// "Data folder, 2 .wolf archives, 143 MB".
    pub summary: String,
    /// Its icon as PNG.
    pub icon_png: Vec<u8>,
    /// The folder packaging reads (the game's folder).
    pub root: PathBuf,
    /// The folder name the builds are kept under.
    pub safe_name: String,
}

fn size_text(bytes: u64) -> String {
    const MB: u64 = 1024 * 1024;
    if bytes >= 1024 * MB {
        format!("{:.1} GB", bytes as f64 / (1024 * MB) as f64)
    } else {
        format!("{} MB", bytes.div_ceil(MB).max(1))
    }
}

/// What the game at `path` is.
///
/// # Errors
/// A sentence: the path is no folder, or holds no WOLF RPG game.
pub fn inspect(path: &Path) -> Result<GameInfo, String> {
    let game = Game::discover(path).map_err(|error| error.to_string())?;
    let files = game.data_files().map_err(|error| error.to_string())?;
    let archives = game.archive_files();
    let bytes: u64 = files
        .iter()
        .chain(&archives)
        .filter_map(|file| std::fs::metadata(&file.source).ok())
        .map(|meta| meta.len())
        .sum();
    let mut parts = Vec::new();
    if game.data_dir.is_some() {
        parts.push(format!("Data folder, {} files", files.len()));
    }
    if !archives.is_empty() {
        parts.push(format!(".wolf archives: {}", archives.len()));
    }
    parts.push(size_text(bytes));
    Ok(GameInfo {
        title: game.label(),
        summary: parts.join(", "),
        icon_png: game.icon().png,
        safe_name: game.safe_name(),
        root: game.root,
    })
}

/// Where a game's builds go when the creator says nothing: `EasyWolf-Exports/<name>` on the
/// Desktop when there is one in `home`, else beside the game's folder.
pub fn default_out_dir(game_root: &Path, safe_name: &str, home: Option<&Path>) -> PathBuf {
    let base = home
        .map(|home| home.join("Desktop"))
        .filter(|desktop| desktop.is_dir())
        .or_else(|| game_root.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("EasyWolf-Exports").join(safe_name)
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))
}

/// Makes one target.
fn make<F: Fetch>(
    target: Target,
    game: &Game,
    request: &PackRequest,
    templates: &Templates<F>,
    say: &mut dyn FnMut(&str),
) -> Result<PathBuf, String> {
    let failed = |error: wolf_packer::error::PackError| error.to_string();
    let template = match templates.template(target.artifact(), say) {
        Ok(path) => path,
        // A template folder may hold the macOS runtime as the bare binary the zip contains.
        Err(error) if target == Target::MacOs => match &request.source {
            Source::Dir(dir) if dir.join(MACOS_BINARY).is_file() => dir.join(MACOS_BINARY),
            _ => return Err(error),
        },
        Err(error) => return Err(error),
    };
    say(&format!("Packaging for {}...", target.label()));
    match target {
        Target::Windows => desktop::assemble_windows(game, &read(&template)?, &request.out),
        Target::Linux => desktop::assemble_linux(game, &read(&template)?, &request.out),
        Target::MacOs => {
            let bytes = read(&template)?;
            let binary = if template.extension().is_some_and(|ext| ext == "zip") {
                desktop::macos_binary_from_zip(&bytes).map_err(failed)?
            } else {
                bytes
            };
            desktop::assemble_macos(game, &binary, &request.out)
        }
        Target::Web => web::assemble_web(game, &read(&template)?, &request.out),
        Target::Android => {
            let key = match (&request.android_key, &request.creator_key) {
                (Some(path), _) => SigningKey::from_files(path, None),
                (None, Some(path)) => SigningKey::load_or_create(path),
                (None, None) => SigningKey::generate(),
            }
            .map_err(failed)?;
            let output = request.out.join(format!("{}.apk", game.safe_name()));
            apk::package_apk(game, &template, &key, &output).map(|_| output)
        }
    }
    .map_err(failed)
}

/// Packages the game of `request` for each of its targets. A target that fails does not stop the
/// others; it is listed in [`Outcome::failed`]. `say` is told what is happening.
///
/// # Errors
/// A sentence when the game cannot be read at all.
pub fn run<F: Fetch>(
    request: &PackRequest,
    templates: &Templates<F>,
    say: &mut dyn FnMut(&str),
) -> Result<Outcome, String> {
    let mut game = Game::discover(&request.game).map_err(|error| error.to_string())?;
    if let Some(title) = request.title.as_deref().filter(|t| !t.trim().is_empty()) {
        game.title = Some(title.to_owned());
    }
    let mut outcome = Outcome::default();
    if request.targets.is_empty() {
        return Err("no platform chosen".to_owned());
    }
    if request.compress != Compress::None {
        outcome.notes.push(
            "Compression is not applied here: the files were packaged as they are (run \
             tools/compress_release.py on the output to recompress them)."
                .to_owned(),
        );
    }
    for &target in &request.targets {
        match make(target, &game, request, templates, say) {
            Ok(path) => outcome.done.push((target, path)),
            Err(error) => outcome.failed.push((target, error)),
        }
    }
    Ok(outcome)
}

/// A message from a packaging worker.
#[derive(Debug)]
pub enum Update {
    /// What the worker is doing.
    Progress(String),
    /// The run ended.
    Done(Result<Outcome, String>),
}

/// A packaging run on a worker thread.
pub struct Job {
    updates: Receiver<Update>,
}

impl Job {
    /// What the worker has said since the last call.
    pub fn poll(&self) -> Vec<Update> {
        self.updates.try_iter().collect()
    }
}

/// Starts `request` on a worker thread, with templates cached below `cache`.
pub fn spawn(request: PackRequest, cache: Option<PathBuf>) -> Job {
    let (sender, updates) = channel();
    std::thread::spawn(move || work(&request, cache, &sender));
    Job { updates }
}

fn work(request: &PackRequest, cache: Option<PathBuf>, sender: &Sender<Update>) {
    let mut say = |text: &str| {
        let _ = sender.send(Update::Progress(text.to_owned()));
    };
    let result = run_with_network(request, cache, &mut say);
    let _ = sender.send(Update::Done(result));
}

/// [`run`] with the network a request needs: none for a template folder, HTTPS for the release.
fn run_with_network(
    request: &PackRequest,
    cache: Option<PathBuf>,
    say: &mut dyn FnMut(&str),
) -> Result<Outcome, String> {
    match &request.source {
        Source::Dir(_) => run(
            request,
            &Templates::new(request.source.clone(), cache, Offline),
            say,
        ),
        Source::Release { .. } => run(
            request,
            &Templates::new(request.source.clone(), cache, Http::new()),
            say,
        ),
    }
}

/// Where the automatic Android key is kept below `data_home`.
pub fn creator_key_path(data_home: Option<&Path>) -> Option<PathBuf> {
    data_home.map(|home| home.join("easywolf").join(CREATOR_KEY_FILE))
}

/// The folder-opening program of the system and what it is given, for "Open Output Folder".
pub fn open_command(folder: &Path) -> (&'static str, Vec<std::ffi::OsString>) {
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    (program, vec![folder.as_os_str().to_owned()])
}

/// Opens `folder` in the system's file manager.
///
/// # Errors
/// A sentence when the program cannot be started.
pub fn open_folder(folder: &Path) -> Result<(), String> {
    let (program, args) = open_command(folder);
    std::process::Command::new(program)
        .args(args)
        .spawn()
        .map(drop)
        .map_err(|error| format!("could not open {}: {error}", folder.display()))
}

/// Runs a packaging request from the command line and prints where each build went.
///
/// # Errors
/// A sentence when the game cannot be read or a target fails.
pub fn run_cli(request: &PackRequest, cache: Option<PathBuf>) -> Result<(), String> {
    let outcome = run_with_network(request, cache, &mut |text| println!("{text}"))?;
    for (target, path) in &outcome.done {
        println!("{}: {}", target.label(), path.display());
    }
    for note in &outcome.notes {
        println!("note: {note}");
    }
    if outcome.failed.is_empty() {
        println!("Done: {}", request.out.display());
        Ok(())
    } else {
        Err(outcome
            .failed
            .iter()
            .map(|(target, error)| format!("{} failed: {error}", target.label()))
            .collect::<Vec<_>>()
            .join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::templates::{SUMS_FILE, sha256_hex};
    use pretty_assertions::assert_eq;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("easywolf-pack-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A game folder with a loose `Data/BasicData` file.
    fn fake_game(root: &Path) -> PathBuf {
        let game = root.join("My Game");
        fs::create_dir_all(game.join("Data/BasicData")).unwrap();
        fs::write(game.join("Data/BasicData/Game.dat"), b"not a real Game.dat").unwrap();
        fs::write(game.join("Data/BasicData/note.txt"), b"x").unwrap();
        game
    }

    fn request(
        game: PathBuf,
        out: PathBuf,
        templates: PathBuf,
        targets: Vec<Target>,
    ) -> PackRequest {
        PackRequest {
            game,
            title: Some("Fancy Title".to_owned()),
            targets,
            out,
            compress: Compress::None,
            source: Source::Dir(templates),
            android_key: None,
            creator_key: None,
        }
    }

    struct NoNetwork;
    impl Fetch for NoNetwork {
        fn get(&self, url: &str, _limit: u64) -> Result<Vec<u8>, String> {
            panic!("no request expected: {url}")
        }
    }

    #[test]
    fn targets_parse_in_the_sheets_order_without_repeats() {
        assert_eq!(
            parse_targets("web, windows,Windows"),
            Ok(vec![Target::Windows, Target::Web])
        );
        assert_eq!(parse_targets("all"), Ok(Target::ALL.to_vec()));
        assert!(parse_targets("windows,beos").unwrap_err().contains("beos"));
        assert!(parse_targets(" , ").is_err());
    }

    #[test]
    fn every_target_has_a_distinct_release_file() {
        let names: std::collections::HashSet<_> =
            Target::ALL.iter().map(|target| target.artifact()).collect();
        assert_eq!(names.len(), 5);
    }

    #[test]
    fn a_folder_without_a_game_is_refused() {
        let root = scratch("nogame");
        let error = inspect(&root).unwrap_err();
        assert!(!error.is_empty());
    }

    #[test]
    fn a_game_is_described_for_the_sheet() {
        let root = scratch("inspect");
        let game = fake_game(&root);
        let info = inspect(&game).unwrap();
        assert!(info.summary.contains("Data folder"), "{}", info.summary);
        assert!(info.summary.contains("MB"), "{}", info.summary);
        assert!(!info.icon_png.is_empty());
        assert!(!info.title.is_empty());
    }

    #[test]
    fn the_default_output_prefers_the_desktop_then_the_games_parent() {
        let root = scratch("outdir");
        let game = root.join("games/G");
        fs::create_dir_all(&game).unwrap();
        let home = root.join("home");
        fs::create_dir_all(&home).unwrap();
        assert_eq!(
            default_out_dir(&game, "G", Some(&home)),
            root.join("games/EasyWolf-Exports/G")
        );
        fs::create_dir_all(home.join("Desktop")).unwrap();
        assert_eq!(
            default_out_dir(&game, "G", Some(&home)),
            home.join("Desktop/EasyWolf-Exports/G")
        );
    }

    #[test]
    fn a_web_build_is_made_from_a_template_folder_offline() {
        let root = scratch("web");
        let game = fake_game(&root);
        let templates = root.join("templates");
        fs::create_dir_all(&templates).unwrap();
        // A template with the one file the packer needs.
        let mut writer = wolf_packer::zip::ZipWriter::new(Vec::new());
        writer
            .add(
                "index.html",
                b"<html><head><title>x</title></head></html>",
                wolf_packer::zip::EntryOptions::stored(0),
            )
            .unwrap();
        let zip = writer.finish().unwrap();
        fs::write(templates.join(Target::Web.artifact()), &zip).unwrap();
        fs::write(
            templates.join(SUMS_FILE),
            format!("{}  {}\n", sha256_hex(&zip), Target::Web.artifact()),
        )
        .unwrap();
        let out = root.join("out");
        let request = request(game, out.clone(), templates.clone(), vec![Target::Web]);
        let source = Templates::new(Source::Dir(templates), None, NoNetwork);
        let outcome = run(&request, &source, &mut |_| {}).unwrap();
        assert!(outcome.failed.is_empty(), "{:?}", outcome.failed);
        let (target, path) = &outcome.done[0];
        assert_eq!(*target, Target::Web);
        assert!(path.starts_with(&out));
        assert!(path.join("index.html").is_file());
        assert!(path.join("game.zip").is_file());
        let index = fs::read_to_string(path.join("index.html")).unwrap();
        assert!(index.contains("Fancy Title"), "the typed title is used");
    }

    #[test]
    fn one_target_failing_does_not_stop_the_others() {
        let root = scratch("partial");
        let game = fake_game(&root);
        let templates = root.join("templates");
        fs::create_dir_all(&templates).unwrap();
        fs::write(templates.join(Target::Linux.artifact()), b"\x7fELF fake").unwrap();
        let request = request(
            game,
            root.join("out"),
            templates.clone(),
            vec![Target::Windows, Target::Linux],
        );
        let source = Templates::new(Source::Dir(templates), None, NoNetwork);
        let outcome = run(&request, &source, &mut |_| {}).unwrap();
        assert_eq!(outcome.failed.len(), 1);
        assert_eq!(outcome.failed[0].0, Target::Windows);
        assert!(outcome.failed[0].1.contains("easywolf-windows-x86_64.exe"));
        assert_eq!(outcome.done.len(), 1);
        assert!(outcome.done[0].1.join("Game").is_file());
        assert!(outcome.summary().contains("Windows failed"));
    }

    #[test]
    fn a_compression_profile_is_reported_as_not_applied() {
        let root = scratch("compress");
        let game = fake_game(&root);
        let templates = root.join("templates");
        fs::create_dir_all(&templates).unwrap();
        fs::write(templates.join(Target::Linux.artifact()), b"\x7fELF fake").unwrap();
        let mut request = request(
            game,
            root.join("out"),
            templates.clone(),
            vec![Target::Linux],
        );
        request.compress = Compress::Balanced;
        let source = Templates::new(Source::Dir(templates), None, NoNetwork);
        let outcome = run(&request, &source, &mut |_| {}).unwrap();
        assert_eq!(outcome.notes.len(), 1);
        assert!(outcome.notes[0].contains("not applied"));
    }

    #[test]
    fn no_target_is_an_error_and_so_is_no_game() {
        let root = scratch("empty");
        let templates = Templates::new(Source::Dir(root.clone()), None, NoNetwork);
        let none = request(fake_game(&root), root.join("o"), root.clone(), Vec::new());
        assert!(run(&none, &templates, &mut |_| {}).is_err());
        let missing = request(
            root.join("nope"),
            root.join("o"),
            root.clone(),
            vec![Target::Web],
        );
        assert!(run(&missing, &templates, &mut |_| {}).is_err());
    }

    #[test]
    fn the_worker_reports_progress_and_the_end() {
        let root = scratch("job");
        let game = fake_game(&root);
        let templates = root.join("templates");
        fs::create_dir_all(&templates).unwrap();
        fs::write(templates.join(Target::Linux.artifact()), b"\x7fELF fake").unwrap();
        let job = spawn(
            request(game, root.join("out"), templates, vec![Target::Linux]),
            None,
        );
        let mut seen = Vec::new();
        for _ in 0..200 {
            seen.extend(job.poll());
            if seen.iter().any(|update| matches!(update, Update::Done(_))) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        assert!(
            seen.iter()
                .any(|u| matches!(u, Update::Progress(text) if text.contains("Linux")))
        );
        let Some(Update::Done(Ok(outcome))) =
            seen.into_iter().find(|u| matches!(u, Update::Done(_)))
        else {
            panic!("the worker did not finish");
        };
        assert!(outcome.failed.is_empty(), "{:?}", outcome.failed);
    }

    #[test]
    fn the_creator_key_lives_in_the_data_home() {
        assert_eq!(
            creator_key_path(Some(Path::new("/d"))),
            Some(PathBuf::from("/d/easywolf/creator-signing.pem"))
        );
        assert_eq!(creator_key_path(None), None);
    }

    #[test]
    fn the_folder_opener_is_the_systems() {
        let (program, args) = open_command(Path::new("/x"));
        assert!(["xdg-open", "open", "explorer"].contains(&program));
        assert_eq!(args, vec![std::ffi::OsString::from("/x")]);
    }
}
