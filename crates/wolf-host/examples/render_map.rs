// crates/wolf-host/examples/render_map.rs
//! Full-map offline exporter: composites a whole `.mps` map into one PNG.
//!
//! ```text
//! cargo run -p wolf-host --example render_map -- [OPTIONS] [<MAP>]
//!     [--target sample|mf|madfather|v3|mayoroba|v2|v224] [--data-dir DIR]
//!     [--all] [-o PATH] [--events|--no-events]
//!     [--layer all|0|1|2|ground|overhead] [--grid] [--collision]
//!     [--autotile-frame N]
//! ```
//!
//! `<MAP>` is a map ID (`3`) or a file under `MapData/` (`003子供部屋.mps`,
//! `TitleMap`); `--all` exports every `.mps` in `MapData/` instead, and `-o`
//! then names the destination folder. The map is drawn in one pass through a
//! camera as large as the map: the panorama, ground tiles, then the overhead
//! (star and triangle) tiles, which is the editor's Tile Mode. `--events`
//! also draws the events' first pages in depth order, between the two tile
//! passes. `--layer` draws a single pass without events.

// Each example uses part of the PNG helpers.
#[allow(dead_code)]
#[path = "png_out/mod.rs"]
mod png_out;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use wolf_core::MapCollision;
use wolf_host::{AssetLoader, GameFiles, LoadedGame, MapAssets, assets, open_dir_files};
use wolf_parsers::WolfMap;
use wolf_render::entity::{event_entities, render_entities};
use wolf_render::tilemap::{StarFilter, TileMapView, render_layer};
use wolf_render::{Camera2D, Color, FrameBuffer, Rect, Texture, render_panorama};

const TARGETS_DIR: &str = ".targets";
/// Target aliases and the `.targets/` folder each names.
const TARGETS: [(&str, &str); 7] = [
    ("sample", "wolf_game"),
    ("mf", "mad_father"),
    ("madfather", "mad_father"),
    ("v3", "wolf_game_v3"),
    ("mayoroba", "mayoroba"),
    ("v2", "wolf_game"),
    ("v224", "wolf_game_v224"),
];

/// Where a game keeps its title artwork, in the order they are tried.
const TITLE_GRAPHICS: [&str; 3] = [
    "SystemFile/TitleGraphic.png",
    "SystemGraphic/TitleGraphic.png",
    "Picture/SPE_TitleB.png",
];
/// Map file stems of the title screen's map, compared ignoring case.
const TITLE_MAPS: [&str; 2] = ["TitleMap", "タイトル"];
/// A captured title screen under a target folder, for games whose title is
/// not an image file in their data.
const TITLE_CAPTURE: &str = "renders/actual/01_title_screen.png";

const GRID_COLOR: Color = Color::rgba(255, 255, 255, 48);
const SOLID_COLOR: Color = Color::rgba(255, 0, 0, 72);
const COUNTER_COLOR: Color = Color::rgba(0, 120, 255, 72);

/// Which tiles (and whether events) the export draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pass {
    All,
    Ground,
    Overhead,
    Layer(usize),
}

impl Pass {
    fn parse(text: &str) -> Option<Self> {
        match text {
            "all" => Some(Self::All),
            "ground" => Some(Self::Ground),
            "overhead" => Some(Self::Overhead),
            _ => text.parse().ok().map(Self::Layer),
        }
    }
}

#[derive(Clone)]
struct Options {
    /// The map to export; `None` with `all`.
    map: Option<String>,
    /// Export every map in `MapData/`.
    all: bool,
    /// The target alias, for the default output folder.
    target: Option<String>,
    data_dir: PathBuf,
    output: Option<PathBuf>,
    events: bool,
    pass: Pass,
    grid: bool,
    collision: bool,
    autotile_frame: u32,
}

fn usage() -> String {
    "usage: render_map [--target sample|mf|madfather|v3|mayoroba|v2|v224] [--data-dir DIR] \
     [--all] [-o PATH] [--events|--no-events] [--layer all|0|1|2|ground|overhead] [--grid] \
     [--collision] [--autotile-frame N] <MAP>|--all"
        .to_owned()
}

fn target_dir(alias: &str) -> Result<PathBuf, String> {
    TARGETS
        .iter()
        .find(|(name, _)| *name == alias)
        .map(|(_, folder)| Path::new(TARGETS_DIR).join(folder))
        .ok_or_else(|| format!("unknown target '{alias}'\n{}", usage()))
}

fn parse_args(args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut args = args;
    let mut map = None;
    let mut target = None;
    let mut data_dir = None;
    let mut output = None;
    // Off by default: the editor's Tile Mode shows the bare tilemap.
    let mut events = false;
    let mut all = false;
    let mut pass = Pass::All;
    let mut grid = false;
    let mut collision = false;
    let mut autotile_frame = 0;
    let value = |args: &mut dyn Iterator<Item = String>, flag: &str| {
        args.next().ok_or_else(|| format!("{flag} needs a value"))
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--target" => target = Some(value(&mut args, &arg)?),
            "--data-dir" => data_dir = Some(PathBuf::from(value(&mut args, &arg)?)),
            "-o" | "--output" => output = Some(PathBuf::from(value(&mut args, &arg)?)),
            "--all" => all = true,
            "--events" => events = true,
            "--no-events" => events = false,
            "--layer" => {
                let text = value(&mut args, &arg)?;
                pass = Pass::parse(&text).ok_or_else(|| format!("bad layer '{text}'"))?;
            }
            "--grid" => grid = true,
            "--collision" => collision = true,
            "--autotile-frame" => {
                let text = value(&mut args, &arg)?;
                autotile_frame = text
                    .parse()
                    .map_err(|_| format!("bad autotile frame '{text}'"))?;
            }
            "-h" | "--help" => return Err(usage()),
            flag if flag.starts_with('-') && flag.len() > 1 => {
                return Err(format!("unknown option '{flag}'\n{}", usage()));
            }
            _ if map.is_none() => map = Some(arg),
            _ => return Err(format!("unexpected argument '{arg}'\n{}", usage())),
        }
    }
    if map.is_none() && !all {
        return Err(usage());
    }
    let target = match (&data_dir, target) {
        (Some(_), _) => None,
        (None, Some(alias)) => Some(alias),
        (None, None) => Some(
            if target_dir("mf")?.join("Data").is_dir() {
                "mf"
            } else {
                "sample"
            }
            .to_owned(),
        ),
    };
    let data_dir = match (data_dir, &target) {
        (Some(dir), _) => dir,
        (None, Some(alias)) => target_dir(alias)?.join("Data"),
        (None, None) => unreachable!("a target is chosen whenever there is no data dir"),
    };
    Ok(Options {
        map,
        all,
        target,
        data_dir,
        output,
        events,
        pass,
        grid,
        collision,
        autotile_frame,
    })
}

/// The map `arg` names, with its ID: a map ID, else a file in `MapData/`.
fn load_map_arg(files: &dyn GameFiles, arg: &str) -> Result<(WolfMap, Option<u32>), String> {
    if let Ok(id) = arg.parse::<u32>() {
        let map =
            AssetLoader::load_map_by_id(files, id).ok_or_else(|| format!("no map with ID {id}"))?;
        return Ok((map, Some(id)));
    }
    let name = arg.replace('\\', "/");
    let name = name.strip_prefix("MapData/").unwrap_or(&name);
    let candidates = [format!("MapData/{name}"), format!("MapData/{name}.mps")];
    let (path, bytes) = candidates
        .iter()
        .find_map(|path| Some((path, files.read(path)?)))
        .ok_or_else(|| format!("no map file '{}' in MapData/", candidates.join("' or '")))?;
    let map = WolfMap::from_bytes(&bytes)
        .map_err(|error| format!("cannot parse map '{arg}': {error:?}"))?;
    Ok((map, resolve_map_id(files, path)))
}

/// The ID of the map file at `path`: the one the system database's map
/// settings name, else its place in the Sample Game's layout.
fn resolve_map_id(files: &dyn GameFiles, path: &str) -> Option<u32> {
    assets::map_id_for_path(files, path).or_else(|| {
        let index = assets::SAMPLE_GAME_MAPS
            .iter()
            .position(|sample| sample.eq_ignore_ascii_case(path))?;
        u32::try_from(index).ok()
    })
}

/// The folder exports go to: `-o`, else the target's `renders/maps/`.
fn output_folder(options: &Options) -> PathBuf {
    match &options.target {
        Some(alias) => target_dir(alias).unwrap_or_default().join("renders/maps"),
        None => PathBuf::from("renders/maps"),
    }
}

fn default_output(options: &Options, map_arg: &str) -> PathBuf {
    let stem = Path::new(map_arg)
        .file_stem()
        .map_or_else(|| map_arg.to_owned(), |s| s.to_string_lossy().into_owned());
    output_folder(options).join(format!("{stem}.png"))
}

fn draw_tile_overlay(fb: &mut FrameBuffer, col: u32, row: u32, tile_size: u32, color: Color) {
    let (x0, y0) = (col.saturating_mul(tile_size), row.saturating_mul(tile_size));
    for y in y0..y0.saturating_add(tile_size) {
        for x in x0..x0.saturating_add(tile_size) {
            fb.blend_pixel(
                i32::try_from(x).unwrap_or(i32::MAX),
                i32::try_from(y).unwrap_or(i32::MAX),
                color,
            );
        }
    }
}

fn draw_collision(fb: &mut FrameBuffer, map: &WolfMap, assets: &MapAssets, tile_size: u32) {
    let collision = MapCollision::new(map, &assets.tileset);
    for row in 0..map.height {
        for col in 0..map.width {
            let (Ok(x), Ok(y)) = (i32::try_from(col), i32::try_from(row)) else {
                continue;
            };
            if collision.has_counter(x, y) {
                draw_tile_overlay(fb, col, row, tile_size, COUNTER_COLOR);
            } else if !collision.is_fully_passable(x, y) {
                draw_tile_overlay(fb, col, row, tile_size, SOLID_COLOR);
            }
        }
    }
}

fn draw_grid(fb: &mut FrameBuffer, tile_size: u32) {
    let step = tile_size.max(1);
    for y in 0..fb.height {
        for x in 0..fb.width {
            if x.is_multiple_of(step) || y.is_multiple_of(step) {
                fb.blend_pixel(
                    i32::try_from(x).unwrap_or(i32::MAX),
                    i32::try_from(y).unwrap_or(i32::MAX),
                    GRID_COLOR,
                );
            }
        }
    }
}

/// Whether `path` (or a map name) is the title screen's map.
fn is_title_map(path: &str) -> bool {
    let name = path.replace('\\', "/");
    let name = name.rsplit('/').next().unwrap_or(&name);
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    TITLE_MAPS
        .iter()
        .any(|title| title.eq_ignore_ascii_case(stem))
}

/// How a map relates to the game's title screen.
struct TitleInfo {
    /// The map is the title screen's map.
    is_map: bool,
    /// The captured title screen to draw, when the target has one.
    capture: Option<PathBuf>,
}

impl TitleInfo {
    fn new(options: &Options, path: &str) -> Self {
        let stem = Path::new(path)
            .file_stem()
            .map_or_else(|| path.to_owned(), |s| s.to_string_lossy().into_owned());
        let is_map = is_title_map(path);
        // Other blank maps (game over, endings) must not show the title.
        Self {
            is_map,
            capture: title_capture(options, &stem).filter(|_| is_map),
        }
    }
}

/// The captured title screen of a v2.x Wolf game or of a `タイトル` map, when the
/// target folder holds one.
fn title_capture(options: &Options, stem: &str) -> Option<PathBuf> {
    let is_mad_father = matches!(options.target.as_deref(), Some("mf" | "madfather"));
    if !is_mad_father && stem != "タイトル" {
        return None;
    }
    let folder = match &options.target {
        Some(alias) => target_dir(alias).ok()?,
        None => options.data_dir.clone(),
    };
    let path = folder.join(TITLE_CAPTURE);
    path.is_file().then_some(path)
}

/// Draws the game's title artwork at the top-left of `fb`, preferring the
/// captured title screen `capture`; false when the game has none.
fn draw_title_graphic(fb: &mut FrameBuffer, files: &dyn GameFiles, capture: Option<&Path>) -> bool {
    let captured = capture
        .and_then(|path| std::fs::read(path).ok())
        .and_then(|bytes| Texture::from_image_bytes(&bytes).ok());
    let Some(texture) = captured.or_else(|| {
        TITLE_GRAPHICS
            .iter()
            .find_map(|file| assets::load_picture_texture(files, file))
    }) else {
        return false;
    };
    let size = Rect::new(0, 0, texture.width, texture.height);
    texture.blit_rect(fb, 0, 0, size);
    true
}

/// Draws `map` into one full-size image and writes it to `output`; returns
/// the size summary for the progress line.
fn render_map(
    options: &Options,
    files: &dyn GameFiles,
    game: &LoadedGame,
    map: &WolfMap,
    map_id: Option<u32>,
    title: &TitleInfo,
    output: &Path,
) -> Result<String, String> {
    // The tile size and sprite cut are the game's settings, not the map's.
    let tile_size = game.tile_size;
    let mut missing = Vec::new();
    let assets = AssetLoader::load_map_assets(files, map, tile_size, &mut missing);
    for what in &missing {
        eprintln!("warning: {what} missing; using a synthetic stand-in");
    }

    let full_width = map.width.saturating_mul(tile_size);
    let full_height = map.height.saturating_mul(tile_size);
    if full_width == 0 || full_height == 0 {
        return Err(format!("map is empty ({}x{} tiles)", map.width, map.height));
    }
    let mut fb = FrameBuffer::new(full_width, full_height);
    // At the origin the camera shows every tile, so one pass draws the map.
    let camera = Camera2D::new(full_width, full_height);
    let view = TileMapView {
        map,
        tileset: &assets.tileset,
        texture: &assets.base_texture,
        autotile_textures: &assets.autotile_textures,
        autotile_frame: options.autotile_frame,
        tile_size,
    };
    let layers = map.layer_count as usize;

    // The panorama lies beneath the ground tiles, so only the passes that
    // draw layer 0 show it.
    if matches!(options.pass, Pass::All | Pass::Ground | Pass::Layer(0)) {
        let panorama = map_id.and_then(|id| wolf_core::map_panorama(&game.databases, id));
        if let Some(Some(spec)) = panorama {
            match assets::load_picture_texture(files, &spec.file) {
                Some(texture) => {
                    render_panorama(&mut fb, &texture, 0.0, 0.0, 0.0, 0.0, spec.scroll_flag);
                }
                None => eprintln!("warning: panorama {} missing; left blank", spec.file),
            }
        }
    }

    // A title map shows the game's title artwork under whatever tiles it has.
    let capture = title.capture.as_deref();
    let mut title_drawn = title.is_map && draw_title_graphic(&mut fb, files, capture);

    let ground = |fb: &mut FrameBuffer, filter| {
        (0..layers).for_each(|layer| render_layer(fb, &camera, &view, layer, filter));
    };
    match options.pass {
        Pass::All => {
            ground(&mut fb, StarFilter::NonStarOnly);
            if options.events {
                let entities = event_entities(
                    &map.events,
                    &[],
                    |_| Some(0),
                    &assets.event_textures,
                    &[],
                    tile_size,
                    game.system_info.character_settings.diagonal_sprites,
                );
                render_entities(&mut fb, &camera, &entities, &assets.base_texture, tile_size);
            }
            ground(&mut fb, StarFilter::StarOnly);
        }
        Pass::Ground => ground(&mut fb, StarFilter::NonStarOnly),
        Pass::Overhead => ground(&mut fb, StarFilter::StarOnly),
        Pass::Layer(layer) => {
            if layer >= layers {
                return Err(format!("map has {layers} layers; no layer {layer}"));
            }
            for filter in [StarFilter::NonStarOnly, StarFilter::StarOnly] {
                render_layer(&mut fb, &camera, &view, layer, filter);
            }
        }
    }
    // Blank tile chips would export as a black box: show the title artwork.
    if !title_drawn && fb.pixels.iter().all(|&pixel| pixel == Color::BLACK) {
        title_drawn = draw_title_graphic(&mut fb, files, capture);
    }
    if title_drawn {
        eprintln!("note: drew the game's title graphic");
    }
    if options.collision {
        draw_collision(&mut fb, map, &assets, tile_size);
    }
    if options.grid {
        draw_grid(&mut fb, tile_size);
    }

    if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
    }
    let image = image::RgbaImage::from_raw(full_width, full_height, fb.to_rgba_bytes())
        .ok_or("framebuffer size does not match its pixels")?;
    png_out::save_png(output, &image).map_err(|error| format!("cannot write {error}"))?;
    Ok(format!(
        "{}x{} tiles of {tile_size}px, {full_width}x{full_height} px",
        map.width, map.height
    ))
}

/// The paths of every map file in `MapData/`, in a fixed order.
fn map_paths(files: &dyn GameFiles) -> Vec<String> {
    let mut paths: Vec<String> = files
        .list("MapData")
        .into_iter()
        .filter(|path| path.to_ascii_lowercase().ends_with(".mps"))
        .collect();
    paths.sort();
    paths
}

/// Exports every map in `MapData/` into one folder; empty placeholder maps are
/// skipped, and maps that fail are reported and make the run fail at the end.
fn run_all(options: &Options, files: &dyn GameFiles, game: &LoadedGame) -> Result<(), String> {
    let paths = map_paths(files);
    if paths.is_empty() {
        return Err("no .mps files in MapData/".to_owned());
    }
    let folder = options
        .output
        .clone()
        .unwrap_or_else(|| output_folder(options));
    std::fs::create_dir_all(&folder)
        .map_err(|error| format!("cannot create {}: {error}", folder.display()))?;
    let mut failed = 0;
    for (index, path) in paths.iter().enumerate() {
        let stem = Path::new(path)
            .file_stem()
            .map_or_else(|| path.clone(), |s| s.to_string_lossy().into_owned());
        let output = folder.join(format!("{stem}.png"));
        let progress = format!("[{}/{}] {}", index + 1, paths.len(), output.display());
        let rendered = files
            .read(path)
            .ok_or_else(|| "cannot read the file".to_owned())
            .and_then(|bytes| {
                WolfMap::from_bytes(&bytes).map_err(|error| format!("cannot parse: {error:?}"))
            })
            .and_then(|map| {
                if map.width == 0 || map.height == 0 {
                    // A deleted editor placeholder, not a failure.
                    return Ok("skipped (empty 0x0 map)".to_owned());
                }
                let map_id = resolve_map_id(files, path);
                let title = TitleInfo::new(options, path);
                // The clean tilemap, then the event layer on top of it when
                // the map has events.
                let clean = Options {
                    events: false,
                    ..options.clone()
                };
                let mut summary = render_map(&clean, files, game, &map, map_id, &title, &output)?;
                if !map.events.is_empty() {
                    let with_events = Options {
                        events: true,
                        ..options.clone()
                    };
                    let events_output = folder.join(format!("{stem}_events.png"));
                    render_map(
                        &with_events,
                        files,
                        game,
                        &map,
                        map_id,
                        &title,
                        &events_output,
                    )?;
                    summary.push_str(&format!(" (+ {})", events_output.display()));
                }
                Ok(summary)
            });
        match rendered {
            Ok(summary) => println!("{progress}: {summary}"),
            Err(message) => {
                eprintln!("{progress}: error: {message}");
                failed += 1;
            }
        }
    }
    if failed == 0 {
        Ok(())
    } else {
        Err(format!("{failed} of {} maps failed", paths.len()))
    }
}

fn run(options: &Options) -> Result<(), String> {
    if !options.data_dir.is_dir() {
        return Err(format!(
            "data directory {} not found",
            options.data_dir.display()
        ));
    }
    let files = open_dir_files(&options.data_dir);
    let game = AssetLoader::load_from(Some(files.clone()));
    let Some(map_arg) = options.map.as_deref().filter(|_| !options.all) else {
        return run_all(options, &*files, &game);
    };
    let (map, map_id) = load_map_arg(&*files, map_arg)?;
    let output = options
        .output
        .clone()
        .unwrap_or_else(|| default_output(options, map_arg));
    let title = TitleInfo::new(options, map_arg);
    let summary = render_map(options, &*files, &game, &map, map_id, &title, &output)?;
    println!("{}: {summary}", output.display());
    Ok(())
}

fn main() -> ExitCode {
    let options = match parse_args(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(2);
        }
    };
    match run(&options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}
