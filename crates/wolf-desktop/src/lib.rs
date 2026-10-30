//! `EasyWolf` desktop runner: the `wolf-desktop` binary is [`run`] with the
//! built-in container formats; a program that adds formats calls [`run`] with
//! its own [`wolf_host::ContainerRegistry`].
//!
//! Usage: `wolf-desktop [GAME]`, where `GAME` is a `.zip` archive (read into
//! memory; its saves go to `<name>.saves` beside it) or a game folder of any
//! shape (the `Data` folder is searched for below it). Without an argument
//! the data directory comes from `EASYWOLF_DATA_DIR`, a `Data` folder (or
//! `Data.wolf`) beside the executable, or the probed defaults; missing assets
//! are replaced by synthetic stand-ins. Characters move in the game's own unit (half tiles in
//! the Sample Game); `EASYWOLF_WHOLE_TILE_STEP=1` moves whole tiles instead
//! (a debug override).
//! `EASYWOLF_LOG` (or `RUST_LOG`) prints the engine's log output to stderr; see
//! the `logger` module for its filters (`vm,var,xfer`, `trace`, `1`, ...).
//! `EASYWOLF_RENDERER` picks the presentation backend: `wgpu`, `softbuffer`,
//! or `auto` (the default: wgpu, falling back to softbuffer).

mod app;
mod asset_loader;
mod audio;
mod engine;
mod icon;
mod input_map;
mod launch;
mod logger;
mod midi;
mod pointer_map;
mod scaler;
mod text_entry;
mod wgpu_presenter;

use std::ffi::OsString;
use std::path::PathBuf;

use winit::event_loop::EventLoop;
use wolf_host::ContainerRegistry;

use app::DesktopApp;
use audio::DesktopAudio;

/// Initial window size as a multiple of the logical resolution.
const DEFAULT_SCALE: u32 = 2;

/// The game as the command line names it, ready to boot.
struct Game {
    loaded: wolf_host::LoadedGame,
    /// The data directory on disk; `None` for an archive or the synthetic game.
    data_dir: Option<PathBuf>,
    window_icon: Option<winit::window::Icon>,
    /// An archive's files, saves folder and fonts.
    archive: Option<Archive>,
}

struct Archive {
    files: std::rc::Rc<dyn wolf_host::GameFiles>,
    save_dir: Option<PathBuf>,
    fonts: Vec<Vec<u8>>,
}

fn load_game(
    argument: Option<&std::path::Path>,
    registry: &ContainerRegistry,
) -> Result<Game, Box<dyn std::error::Error>> {
    match launch::resolve(argument) {
        launch::Source::Archive(path) => {
            let wolf_host::sideload::Sideloaded { files, fonts, icon } =
                wolf_host::sideload::open_zip_file(&path)?;
            let files = wolf_host::open_memory_files_with(files, registry);
            let loaded = wolf_host::AssetLoader::load_from(Some(files.clone()));
            let slug =
                wolf_host::sideload::GameDescriptor::slug_for(&path, true, Some(&loaded.title));
            let save_dir = launch::archive_save_dir(&path, &slug, launch::data_home().as_deref());
            Ok(Game {
                loaded,
                data_dir: None,
                window_icon: icon.as_deref().and_then(icon::icon_from_bytes),
                archive: Some(Archive {
                    files,
                    save_dir,
                    fonts,
                }),
            })
        }
        launch::Source::Disk(explicit_dir) => {
            if let Some(dir) = &explicit_dir
                && let Some(refusal) = wolf_host::sideload::disk_refusal(dir)
            {
                return Err(refusal.to_string().into());
            }
            if let Some(dir) = &explicit_dir
                && !asset_loader::is_data_dir(dir, registry)
            {
                eprintln!(
                    "warning: {} has no BasicData/, MapData/ or Data.wolf; searching elsewhere",
                    dir.display()
                );
            }
            let data_dir = asset_loader::discover_data_dir(explicit_dir.as_deref(), registry);
            let loaded = asset_loader::load_from(data_dir.as_deref(), registry);
            let window_icon = icon::discover_window_icon(data_dir.as_deref());
            Ok(Game {
                loaded,
                data_dir,
                window_icon,
                archive: None,
            })
        }
    }
}

/// The environment variable that names the archive key, as `--game-passphrase`.
const ARCHIVE_KEY_ENV: &str = "EASYWOLF_GAME_PASSPHRASE";

/// What the command line asks for.
#[derive(Debug, PartialEq, Eq)]
struct CommandLine {
    /// The game: a folder, or a `.zip` or `.wolf` file.
    game: Option<PathBuf>,
    /// The archive key in hexadecimal, from `--game-passphrase` or the environment.
    game_passphrase: Option<String>,
}

/// Reads `args` (the program name first): the game, and `--game-passphrase <hex>`
/// (or `--game-passphrase=<hex>`) for a game whose creator keyed its archives.
/// `env_key` is the key from the environment, used when the flag is absent.
fn parse_command_line(
    args: impl IntoIterator<Item = OsString>,
    env_key: Option<String>,
) -> Result<CommandLine, String> {
    let mut game = None;
    let mut game_passphrase = None;
    let mut args = args.into_iter().skip(1);
    while let Some(arg) = args.next() {
        let text = arg.to_string_lossy();
        if text == "--game-passphrase" {
            let value = args
                .next()
                .ok_or("--game-passphrase needs the key in hexadecimal")?;
            game_passphrase = Some(value.to_string_lossy().into_owned());
        } else if let Some(value) = text.strip_prefix("--game-passphrase=") {
            game_passphrase = Some(value.to_owned());
        } else if game.is_none() {
            game = Some(PathBuf::from(&arg));
        } else {
            return Err(format!("unexpected argument {text}"));
        }
    }
    Ok(CommandLine {
        game,
        game_passphrase: game_passphrase.or(env_key.filter(|key| !key.trim().is_empty())),
    })
}

/// What a player is told when `refusal` stops the game.
fn refusal_message(refusal: wolf_host::Refusal) -> String {
    if refusal.wants_key() {
        format!("{refusal} Pass it with --game-passphrase <hex> or {ARCHIVE_KEY_ENV}.")
    } else {
        refusal.to_string()
    }
}

/// Runs the desktop player with the command line `args` (the program name
/// first, then the game and its options) reading the container formats of
/// `registry`.
///
/// # Errors
///
/// The game cannot be read, or the window cannot be opened.
pub fn run(
    args: impl IntoIterator<Item = OsString>,
    registry: ContainerRegistry,
) -> Result<(), Box<dyn std::error::Error>> {
    logger::init_from_env();
    let command = parse_command_line(args, std::env::var(ARCHIVE_KEY_ENV).ok())?;
    let registry = match command.game_passphrase {
        Some(key) => registry.with_game_passphrase(wolf_host::parse_game_passphrase(&key)?),
        None => registry,
    };
    let argument = command.game;
    let Game {
        loaded,
        data_dir,
        window_icon: icon,
        archive,
    } = load_game(argument.as_deref(), &registry)?;
    if let Some(refusal) = loaded.refusal {
        return Err(refusal_message(refusal).into());
    }

    println!("Booting EasyWolf Desktop...");
    match (&archive, &data_dir) {
        (Some(_), _) => println!(
            "  Archive:     {}",
            argument
                .as_deref()
                .map_or_else(String::new, |path| path.display().to_string())
        ),
        (None, Some(dir)) => println!("  Data:        {}", dir.display()),
        (None, None) => println!("  Data:        none found"),
    }
    if !loaded.synthetic.is_empty() {
        println!("  Synthetic:   {}", loaded.synthetic.join(", "));
    }
    println!("  Title:       {}", loaded.title);
    println!(
        "  Resolution:  {}x{}",
        loaded.resolution_width, loaded.resolution_height
    );
    println!("  Target FPS:  {}", loaded.fps);
    println!(
        "  Map size:    {}x{} (layers: {})",
        loaded.map.width, loaded.map.height, loaded.map.layer_count
    );
    println!(
        "  Events:      {} ({} character sheets loaded)",
        loaded.map.events.len(),
        loaded.event_textures.len()
    );
    println!(
        "  Spawn point: ({}, {})",
        loaded.player_start.0, loaded.player_start.1
    );

    let title = loaded.title.clone();
    let fps = loaded.fps;
    let mut host = engine::desktop_host(loaded, data_dir.as_deref());
    match &archive {
        Some(archive) => {
            if let Some(dir) = &archive.save_dir {
                println!("  Saves:       {}", dir.display());
                host.set_game_folder(std::rc::Rc::new(wolf_host::DiskGameFolder::new(dir)));
            } else {
                println!("  Saves:       none (no writable folder; the game runs unsaved)");
            }
            host.add_game_fonts(archive.fonts.iter().cloned());
            host.use_system_fonts();
        }
        None => engine::load_fonts(&mut host, data_dir.as_deref()),
    }
    println!("  Fonts:       {}", fonts_summary(&host));
    // A new run rolls new numbers; tests keep the default seed.
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    #[allow(clippy::cast_possible_truncation)]
    let seed = seed as u64;
    host.events.world.random = wolf_core::SeededRandom::new(seed);
    // The game's own movement unit (half tiles in the Sample Game),
    // unless the debug override asks for whole tiles.
    let whole_tiles = std::env::var_os(engine::WHOLE_TILE_STEP_VAR).is_some_and(|v| v == "1");
    let half_tiles = engine::configure_step_unit(&mut host, whole_tiles);
    if whole_tiles {
        println!(
            "  Movement:    whole tiles ({}=1)",
            engine::WHOLE_TILE_STEP_VAR
        );
    } else if half_tiles {
        println!("  Movement:    the game's unit (half tiles)");
    } else {
        println!("  Movement:    the game's unit (whole tiles)");
    }
    let audio = DesktopAudio::new(data_dir);
    let audio = match archive {
        Some(archive) => audio.with_files(archive.files),
        None => audio,
    };
    println!(
        "  Audio:       {}",
        if audio.has_output() {
            "default output device"
        } else {
            "none (silent)"
        }
    );
    match audio.soundfont_path() {
        Some(path) => println!("  SoundFont:   {}", path.display()),
        None => println!("  SoundFont:   none found (MIDI music skipped)"),
    }
    host.set_audio(Box::new(audio));
    let mut app = DesktopApp::new(host, title, icon, fps, DEFAULT_SCALE);
    EventLoop::new()?.run_app(&mut app)?;
    Ok(())
}

/// The fonts text is drawn with, for the boot log: each slot's family, the
/// fallback's, or the built-in bitmap font when none was found.
fn fonts_summary(host: &wolf_host::EngineHost) -> String {
    let fonts = host.fonts.borrow();
    let mut loaded: Vec<String> = fonts
        .loaded_slots()
        .into_iter()
        .map(|slot| format!("{slot}: {}", fonts.font_name(slot).unwrap_or("?")))
        .collect();
    if let Some(name) = fonts.fallback_name() {
        loaded.push(format!("fallback: {name}"));
    }
    if loaded.is_empty() {
        format!(
            "none found for \"{}\" (built-in bitmap font)",
            host.font_name(0)
        )
    } else {
        loaded.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use wolf_host::sideload::test_support::zip;

    fn fixture_game_dat() -> Vec<u8> {
        std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../wolf-parsers/tests/fixtures/blank_project/Data/BasicData/Game.dat"),
        )
        .unwrap()
    }

    #[test]
    fn a_zip_argument_boots_from_memory_with_its_title_and_fonts() {
        let root = std::env::temp_dir().join(format!("easywolf-main-zip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("Sample Game.zip");
        std::fs::write(
            &path,
            zip(&[
                (b"Sample/Data/BasicData/Game.dat", &fixture_game_dat(), true),
                (b"Sample/Data/MapData/a.mps", b"map", true),
                (b"Sample/Font.ttf", b"font", true),
            ]),
        )
        .unwrap();

        let game = load_game(Some(&path), &ContainerRegistry::builtin()).unwrap();
        assert_eq!(game.loaded.title, "New Game");
        assert_eq!(game.data_dir, None);
        let archive = game.archive.expect("an archive");
        assert_eq!(archive.fonts, vec![b"font".to_vec()]);
        assert_eq!(archive.save_dir, Some(root.join("Sample Game.saves")));
        assert!(archive.files.read("MapData/a.mps").is_some());
        assert!(archive.files.read("Sample/Font.ttf").is_none());

        // A zip that cannot be read is an error, not a synthetic game.
        let junk = root.join("junk.zip");
        std::fs::write(&junk, b"nope").unwrap();
        assert!(load_game(Some(&junk), &ContainerRegistry::builtin()).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_command_line_names_the_game_and_the_archive_key() {
        let parse = |args: &[&str], env: Option<&str>| {
            parse_command_line(args.iter().map(OsString::from), env.map(str::to_owned))
        };
        let command = |game: Option<&str>, key: Option<&str>| CommandLine {
            game: game.map(PathBuf::from),
            game_passphrase: key.map(str::to_owned),
        };
        assert_eq!(parse(&["easywolf"], None), Ok(command(None, None)));
        assert_eq!(
            parse(&["easywolf", "Game"], None),
            Ok(command(Some("Game"), None))
        );
        assert_eq!(
            parse(&["easywolf", "--game-passphrase", "4a6f", "Game"], None),
            Ok(command(Some("Game"), Some("4a6f")))
        );
        assert_eq!(
            parse(&["easywolf", "Game", "--game-passphrase=4a6f"], Some("ff")),
            Ok(command(Some("Game"), Some("4a6f"))),
            "the flag wins over the environment"
        );
        assert_eq!(
            parse(&["easywolf", "Game"], Some("ff")),
            Ok(command(Some("Game"), Some("ff")))
        );
        assert_eq!(
            parse(&["easywolf", "Game"], Some("  ")),
            Ok(command(Some("Game"), None))
        );
        assert!(parse(&["easywolf", "--game-passphrase"], None).is_err());
        assert!(parse(&["easywolf", "A", "B"], None).is_err());
    }

    #[test]
    fn a_refusal_that_a_key_could_lift_says_how_to_give_it() {
        let protected = refusal_message(wolf_host::Refusal::Protected);
        assert!(protected.starts_with("This game uses WOLF RPG Editor Pro protection"));
        assert!(!protected.contains("--game-passphrase"));
        let needs = refusal_message(wolf_host::Refusal::NeedsKey);
        assert!(needs.contains("--game-passphrase") && needs.contains("EASYWOLF_GAME_PASSPHRASE"));
    }

    #[test]
    fn a_folder_argument_finds_the_nested_data_directory() {
        let root = std::env::temp_dir().join(format!("easywolf-main-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let basic = root.join("Release/Game/Data/BasicData");
        std::fs::create_dir_all(&basic).unwrap();
        std::fs::write(basic.join("Game.dat"), fixture_game_dat()).unwrap();

        let game = load_game(Some(&root), &ContainerRegistry::builtin()).unwrap();
        assert_eq!(game.data_dir, Some(root.join("Release/Game/Data")));
        assert_eq!(game.loaded.title, "New Game");
        assert!(game.archive.is_none());
        let _ = std::fs::remove_dir_all(&root);
    }
}
