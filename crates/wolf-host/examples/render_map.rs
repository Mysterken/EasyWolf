// crates/wolf-host/examples/render_map.rs
//! Full-map offline exporter: composites a whole `.mps` map into one PNG.
//!
//! ```text
//! cargo run -p wolf-host --example render_map -- [OPTIONS] <MAP>
//!     [--target sample|mf|madfather|v3|mayoroba|v2|v224] [--data-dir DIR]
//!     [-o FILE] [--no-events] [--layer all|0|1|2|ground|overhead]
//!     [--grid] [--collision] [--autotile-frame N]
//! ```
//!
//! `<MAP>` is a map ID (`3`) or a file under `MapData/` (`003子供部屋.mps`,
//! `TitleMap`). The map is drawn in one pass through a camera as large as the
//! map: ground tiles, event sprites in depth order, then the overhead (star
//! and triangle) tiles. Events show their first page, as placed in the editor.
//! `--layer` draws a single pass without events.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use wolf_core::MapCollision;
use wolf_host::{AssetLoader, GameFiles, MapAssets, open_dir_files};
use wolf_parsers::WolfMap;
use wolf_render::entity::{event_entities, render_entities};
use wolf_render::tilemap::{StarFilter, TileMapView, render_layer};
use wolf_render::{Camera2D, Color, FrameBuffer};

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

struct Options {
    map: String,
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
     [-o FILE] [--no-events] [--layer all|0|1|2|ground|overhead] [--grid] [--collision] \
     [--autotile-frame N] <MAP>"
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
    let mut events = true;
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
    let map = map.ok_or_else(usage)?;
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

/// The map `arg` names: a map ID, else a file in `MapData/`.
fn load_map_arg(files: &dyn GameFiles, arg: &str) -> Result<WolfMap, String> {
    if let Ok(id) = arg.parse::<u32>() {
        return AssetLoader::load_map_by_id(files, id)
            .ok_or_else(|| format!("no map with ID {id}"));
    }
    let name = arg.replace('\\', "/");
    let name = name.strip_prefix("MapData/").unwrap_or(&name);
    let candidates = [format!("MapData/{name}"), format!("MapData/{name}.mps")];
    let bytes = candidates
        .iter()
        .find_map(|path| files.read(path))
        .ok_or_else(|| format!("no map file '{}' in MapData/", candidates.join("' or '")))?;
    WolfMap::from_bytes(&bytes).map_err(|error| format!("cannot parse map '{arg}': {error:?}"))
}

fn default_output(options: &Options) -> PathBuf {
    let stem = Path::new(&options.map)
        .file_stem()
        .map_or_else(|| options.map.clone(), |s| s.to_string_lossy().into_owned());
    let folder = match &options.target {
        Some(alias) => target_dir(alias).unwrap_or_default().join("renders/maps"),
        None => PathBuf::from("renders/maps"),
    };
    folder.join(format!("{stem}.png"))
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

fn run(options: &Options) -> Result<PathBuf, String> {
    if !options.data_dir.is_dir() {
        return Err(format!(
            "data directory {} not found",
            options.data_dir.display()
        ));
    }
    let files = open_dir_files(&options.data_dir);
    let map = load_map_arg(&*files, &options.map)?;
    // The tile size and sprite cut are the game's settings, not the map's.
    let game = AssetLoader::load_from(Some(files.clone()));
    let tile_size = game.tile_size;
    let mut missing = Vec::new();
    let assets = AssetLoader::load_map_assets(&*files, &map, tile_size, &mut missing);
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
        map: &map,
        tileset: &assets.tileset,
        texture: &assets.base_texture,
        autotile_textures: &assets.autotile_textures,
        autotile_frame: options.autotile_frame,
        tile_size,
    };
    let layers = map.layer_count as usize;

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
                    0,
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
    if options.collision {
        draw_collision(&mut fb, &map, &assets, tile_size);
    }
    if options.grid {
        draw_grid(&mut fb, tile_size);
    }

    let output = options
        .output
        .clone()
        .unwrap_or_else(|| default_output(options));
    if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
    }
    let image = image::RgbaImage::from_raw(full_width, full_height, fb.to_rgba_bytes())
        .ok_or("framebuffer size does not match its pixels")?;
    image
        .save(&output)
        .map_err(|error| format!("cannot write {}: {error}", output.display()))?;
    println!(
        "{}: {}x{} tiles of {tile_size}px, {full_width}x{full_height} px",
        output.display(),
        map.width,
        map.height
    );
    Ok(output)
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
        Ok(_) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}
