//! Full-map offline exporter: composites a whole `.mps` map into one PNG.
//!
//! ```text
//! cargo run -p wolf-tools --bin render_map -- [OPTIONS] [<MAP>]
//!     [--target sample|v200|v3|v3733|v3735|v300_utf8|v2|v224|v224z] [--data-dir DIR]
//!     [--all] [-o PATH] [--events|--no-events]
//!     [--layer all|0|1|2|ground|overhead] [--grid] [--collision]
//!     [--autotile-frame N] [--split] [--jobs N]
//! ```
//!
//! `<MAP>` is a map ID (`3`) or a file under `MapData/` (`003子供部屋.mps`,
//! `TitleMap`); `--all` exports every `.mps` in `MapData/` instead, and `-o`
//! then names the destination folder. The map is drawn in one pass through a
//! camera as large as the map: the panorama, ground tiles, then the overhead
//! (star and triangle) tiles, which is the editor's Tile Mode. `--events`
//! also draws the events' first pages in depth order, between the two tile
//! passes. `--layer` draws a single pass without events.
//!
//! `--split` also writes each pass of a map as its own transparent PNG under
//! `layers/<stem>/` beside the export (the parity atlas stacks them): the
//! panorama, each layer's ground tiles, the events, the overhead tiles of all
//! layers, the collision overlay, the autotile frames of each layer, a preview
//! at most 1024 px on its longer side and `map.json` (layers, autotile frame
//! counts, panorama, events). Stacking the panorama through the overhead tiles
//! gives the `_events` export. Title maps keep only their flat export.
//!
//! `--all` exports several maps at once (`--jobs N`, default one per core up to 8); each
//! worker thread opens its own view of the game files, and the progress lines come in
//! completion order.

use wolf_tools::game_data;
use wolf_tools::png_out;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use wolf_core::MapCollision;
use wolf_core::collision::AUTOTILE_ID_BASE;
use wolf_host::{AssetLoader, GameFiles, LoadedGame, MapAssets, assets, open_dir_files};
use wolf_parsers::WolfMap;
use wolf_render::entity::{event_entities, render_entities};
use wolf_render::tilemap::{StarFilter, TileMapView, render_layer};
use wolf_render::{Camera2D, Color, FrameBuffer, Rect, Texture, render_panorama};

const TARGETS_DIR: &str = ".targets";
/// Target aliases and the reference-games folder each names.
const TARGETS: [(&str, &str); 10] = [
    ("sample", "wolf_game_v3691_en"),
    ("v3691", "wolf_game_v3691_en"),
    ("v200", "v200"),
    ("v3", "wolf_game_v3733_ja"),
    ("v3733", "wolf_game_v3733_ja"),
    ("v3735", "wolf_game_v3735_ja"),
    ("v300_utf8", "v300_utf8"),
    ("v2", "wolf_game_v3691_en"),
    ("v224", "wolf_game_v224z_en"),
    ("v224z", "wolf_game_v224z_en"),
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

/// The most worker threads `--all` starts unasked: every worker holds a map's images, and the
/// encoder, not the core count, bounds the gain beyond this.
const MAX_DEFAULT_JOBS: usize = 8;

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
    /// Also write each pass as a transparent layer (`layers/<stem>/`).
    split: bool,
    /// Worker threads for `--all`; `None` picks one per core, up to [`MAX_DEFAULT_JOBS`].
    jobs: Option<usize>,
}

fn usage() -> String {
    "usage: render_map [--target sample|v200|v3|v3733|v3735|v300_utf8|v2|v224|v224z] [--data-dir DIR] \
     [--all] [-o PATH] [--events|--no-events] [--layer all|0|1|2|ground|overhead] [--grid] \
     [--collision] [--autotile-frame N] [--split] [--jobs N] <MAP>|--all"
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
    let mut split = false;
    let mut jobs = None;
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
            "--split" => split = true,
            "--jobs" => {
                let text = value(&mut args, &arg)?;
                jobs = Some(
                    text.parse::<usize>()
                        .ok()
                        .filter(|&count| count > 0)
                        .ok_or_else(|| format!("bad job count '{text}'"))?,
                );
            }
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
            if game_data::data_dir(&target_dir("v200")?).is_dir() {
                "v200"
            } else {
                "sample"
            }
            .to_owned(),
        ),
    };
    let data_dir = match (data_dir, &target) {
        (Some(dir), _) => dir,
        (None, Some(alias)) => game_data::data_dir(&target_dir(alias)?),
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
        split,
        jobs,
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

/// The captured title screen of the v2 game or of a `タイトル` map, when the
/// target folder holds one.
fn title_capture(options: &Options, stem: &str) -> Option<PathBuf> {
    let is_v200 = matches!(options.target.as_deref(), Some("v200"));
    if !is_v200 && stem != "タイトル" {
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

/// The map's panorama, its scroll flag and its file, when it has one that loads.
fn load_panorama(
    files: &dyn GameFiles,
    game: &LoadedGame,
    map_id: Option<u32>,
) -> Option<(Texture, i32, String)> {
    let spec = map_id.and_then(|id| wolf_core::map_panorama(&game.databases, id))??;
    match assets::load_picture_texture(files, &spec.file) {
        Some(texture) => Some((texture, spec.scroll_flag, spec.file)),
        None => {
            eprintln!("warning: panorama {} missing; left blank", spec.file);
            None
        }
    }
}

/// What the passes of one map draw with.
struct PassContext<'a> {
    map: &'a WolfMap,
    assets: &'a MapAssets,
    tile_size: u32,
    autotile_frame: u32,
    diagonal_sprites: bool,
    /// At the origin and as large as the map, so one pass draws every tile.
    camera: Camera2D,
    panorama: Option<(Texture, i32)>,
}

impl<'a> PassContext<'a> {
    fn new(
        map: &'a WolfMap,
        assets: &'a MapAssets,
        tile_size: u32,
        autotile_frame: u32,
        diagonal_sprites: bool,
        panorama: Option<(Texture, i32)>,
    ) -> Self {
        let camera = Camera2D::new(
            map.width.saturating_mul(tile_size),
            map.height.saturating_mul(tile_size),
        );
        Self {
            map,
            assets,
            tile_size,
            autotile_frame,
            diagonal_sprites,
            camera,
            panorama,
        }
    }

    fn view(&self, autotile_frame: u32) -> TileMapView<'_> {
        TileMapView {
            map: self.map,
            tileset: &self.assets.tileset,
            texture: &self.assets.base_texture,
            autotile_textures: &self.assets.autotile_textures,
            autotile_frame,
            tile_size: self.tile_size,
            map_loop: (false, false),
        }
    }

    fn layers(&self) -> usize {
        self.map.layer_count as usize
    }
}

/// The tiles of every layer that `filter` accepts.
fn draw_ground(fb: &mut FrameBuffer, ctx: &PassContext, filter: StarFilter) {
    let view = ctx.view(ctx.autotile_frame);
    (0..ctx.layers()).for_each(|layer| render_layer(fb, &ctx.camera, &view, layer, filter));
}

/// The events' first pages, in depth order.
fn draw_events(fb: &mut FrameBuffer, ctx: &PassContext) {
    let entities = event_entities(
        &ctx.map.events,
        &[],
        |_| Some(0),
        &ctx.assets.event_textures,
        &[],
        ctx.tile_size,
        ctx.diagonal_sprites,
    );
    render_entities(
        fb,
        &ctx.camera,
        &entities,
        &ctx.assets.base_texture,
        ctx.tile_size,
    );
}

/// The editor's Tile Mode: ground tiles, then the events when `events`, then the overhead tiles
/// (triangle tiles, then star tiles), each cell's layers in the order the game draws them.
fn draw_all(fb: &mut FrameBuffer, ctx: &PassContext, events: bool) {
    draw_ground(fb, ctx, StarFilter::GroundPass);
    if events {
        draw_events(fb, ctx);
    }
    draw_ground(fb, ctx, StarFilter::TriangleChipsOnly);
    draw_ground(fb, ctx, StarFilter::StarChipsOnly);
}

/// One pass of a `--split` export, each drawn on its own transparent image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SplitPass {
    Panorama,
    /// A layer's ground (non-star) tiles.
    Layer(usize),
    Events,
    /// The star tiles of every layer.
    Overhead,
    Collision,
}

impl SplitPass {
    fn file_name(self) -> String {
        match self {
            Self::Panorama => "panorama.png".to_owned(),
            Self::Layer(layer) => format!("layer{layer}.png"),
            Self::Events => "events.png".to_owned(),
            Self::Overhead => "overhead.png".to_owned(),
            Self::Collision => "collision.png".to_owned(),
        }
    }
}

/// The passes of a map in stacking order: the order [`draw_all`] draws in, then the overlay.
fn split_passes(layer_count: usize, has_panorama: bool, has_events: bool) -> Vec<SplitPass> {
    has_panorama
        .then_some(SplitPass::Panorama)
        .into_iter()
        .chain((0..layer_count).map(SplitPass::Layer))
        .chain(has_events.then_some(SplitPass::Events))
        .chain([SplitPass::Overhead, SplitPass::Collision])
        .collect()
}

fn transparent(width: u32, height: u32) -> FrameBuffer {
    let mut fb = FrameBuffer::new(width, height);
    fb.clear(Color::TRANSPARENT);
    fb
}

fn draw_split_pass(fb: &mut FrameBuffer, pass: SplitPass, ctx: &PassContext) {
    match pass {
        SplitPass::Panorama => {
            if let Some((texture, scroll_flag)) = &ctx.panorama {
                render_panorama(fb, texture, 0.0, 0.0, 0.0, 0.0, *scroll_flag);
            }
        }
        SplitPass::Layer(layer) => {
            let view = ctx.view(ctx.autotile_frame);
            render_layer(fb, &ctx.camera, &view, layer, StarFilter::NonStarOnly);
        }
        SplitPass::Events => draw_events(fb, ctx),
        SplitPass::Overhead => draw_ground(fb, ctx, StarFilter::StarOnly),
        SplitPass::Collision => draw_collision(fb, ctx.map, ctx.assets, ctx.tile_size),
    }
}

/// Per layer, the most frames among the autotiles it uses (an autotile image's width over the
/// tile size); only layers with an animated autotile.
fn autotile_frame_counts(map: &WolfMap, view: &TileMapView) -> BTreeMap<usize, u32> {
    let cells = (map.width as usize).saturating_mul(map.height as usize);
    let mut counts = BTreeMap::new();
    for layer in 0..map.layer_count as usize {
        let start = layer.saturating_mul(cells);
        let frames = map
            .tiles
            .iter()
            .skip(start)
            .take(cells)
            .filter(|&&raw| raw >= AUTOTILE_ID_BASE)
            .filter_map(|&raw| {
                let index = MapCollision::tile_slot(raw).checked_sub(1)?;
                let texture = view.autotile_textures.get(index)?.as_ref()?;
                Some((texture.width / view.tile_size.max(1)).max(1))
            })
            .max()
            .unwrap_or(1);
        if frames > 1 {
            counts.insert(layer, frames);
        }
    }
    counts
}

/// The longest side of a map preview.
const PREVIEW_SIDE: u32 = 1024;

/// A map's size scaled so its longer side is at most [`PREVIEW_SIDE`], rounded down.
fn preview_size(width: u32, height: u32) -> (u32, u32) {
    let longer = width.max(height);
    if longer <= PREVIEW_SIDE {
        return (width, height);
    }
    let scale = |side: u32| {
        u32::try_from(u64::from(side) * u64::from(PREVIEW_SIDE) / u64::from(longer)).unwrap_or(1)
    };
    (scale(width).max(1), scale(height).max(1))
}

/// `fb` scaled to [`preview_size`], nearest neighbour.
fn preview(fb: &FrameBuffer) -> FrameBuffer {
    let (width, height) = preview_size(fb.width, fb.height);
    let mut out = FrameBuffer::new(width, height);
    let source = |dest: u32, size: u32, full: u32| {
        u32::try_from(u64::from(dest) * u64::from(full) / u64::from(size.max(1))).unwrap_or(0)
    };
    for y in 0..height {
        for x in 0..width {
            if let Some(pixel) =
                fb.get_pixel(source(x, width, fb.width), source(y, height, fb.height))
            {
                out.set_pixel(
                    i32::try_from(x).unwrap_or(i32::MAX),
                    i32::try_from(y).unwrap_or(i32::MAX),
                    pixel,
                );
            }
        }
    }
    out
}

/// `text` as a JSON string.
fn json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if u32::from(c) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The `map.json` of a split export: size, layers, autotile frame counts, panorama and events.
fn map_sidecar(
    map: &WolfMap,
    tile_size: u32,
    layers: &[usize],
    frames: &BTreeMap<usize, u32>,
    panorama: Option<&str>,
) -> String {
    let layers: Vec<String> = layers.iter().map(ToString::to_string).collect();
    let frames: Vec<String> = frames
        .iter()
        .map(|(layer, count)| format!("\"{layer}\":{count}"))
        .collect();
    let events: Vec<String> = map
        .events
        .iter()
        .map(|event| {
            format!(
                "{{\"id\":{},\"name\":{},\"x\":{},\"y\":{},\"pages\":{}}}",
                event.id,
                json_string(&event.name.0),
                event.x,
                event.y,
                event.pages.len()
            )
        })
        .collect();
    format!(
        "{{\"width\":{},\"height\":{},\"tile_size\":{tile_size},\"layers\":[{}],\"autotile_frames\":{{{}}},\"panorama\":{},\"events\":[{}]}}\n",
        map.width,
        map.height,
        layers.join(","),
        frames.join(","),
        panorama.map_or_else(|| "null".to_owned(), json_string),
        events.join(",")
    )
}

fn save_frame(fb: &FrameBuffer, path: &Path) -> Result<(), String> {
    let image = image::RgbaImage::from_raw(fb.width, fb.height, fb.to_rgba_bytes())
        .ok_or("framebuffer size does not match its pixels")?;
    png_out::save_png(path, &image).map_err(|error| format!("cannot write {error}"))
}

/// One map to export: its data, its loaded images and its ID.
struct MapInput<'a> {
    map: &'a WolfMap,
    assets: &'a MapAssets,
    id: Option<u32>,
}

/// A map's tileset, autotile and character images, loaded once for all of its exports.
fn load_assets(files: &dyn GameFiles, map: &WolfMap, tile_size: u32) -> MapAssets {
    let mut missing = Vec::new();
    let assets = AssetLoader::load_map_assets(files, map, tile_size, &mut missing);
    for what in &missing {
        eprintln!("warning: {what} missing; using a synthetic stand-in");
    }
    assets
}

/// Writes the `--split` export of `map` into `folder`; returns the summary for the progress line.
fn render_split(
    options: &Options,
    files: &dyn GameFiles,
    game: &LoadedGame,
    input: &MapInput,
    folder: &Path,
) -> Result<String, String> {
    let (map, assets, map_id) = (input.map, input.assets, input.id);
    let tile_size = game.tile_size;
    let (width, height) = (
        map.width.saturating_mul(tile_size),
        map.height.saturating_mul(tile_size),
    );
    if width == 0 || height == 0 {
        return Err(format!("map is empty ({}x{} tiles)", map.width, map.height));
    }
    let panorama = load_panorama(files, game, map_id);
    let panorama_file = panorama.as_ref().map(|(_, _, file)| file.clone());
    let ctx = PassContext::new(
        map,
        assets,
        tile_size,
        options.autotile_frame,
        game.system_info.character_settings.diagonal_sprites,
        panorama.map(|(texture, scroll_flag, _)| (texture, scroll_flag)),
    );
    let passes = split_passes(ctx.layers(), ctx.panorama.is_some(), !map.events.is_empty());
    for &pass in &passes {
        let mut fb = transparent(width, height);
        draw_split_pass(&mut fb, pass, &ctx);
        save_frame(&fb, &folder.join(pass.file_name()))?;
    }
    let frames = autotile_frame_counts(map, &ctx.view(0));
    for (&layer, &count) in &frames {
        for frame in 1..count {
            let mut fb = transparent(width, height);
            render_layer(
                &mut fb,
                &ctx.camera,
                &ctx.view(frame),
                layer,
                StarFilter::NonStarOnly,
            );
            save_frame(&fb, &folder.join(format!("layer{layer}_f{frame}.png")))?;
        }
    }
    let mut combined = FrameBuffer::new(width, height);
    draw_split_pass(&mut combined, SplitPass::Panorama, &ctx);
    draw_all(&mut combined, &ctx, true);
    save_frame(&preview(&combined), &folder.join("preview.png"))?;
    let layers: Vec<usize> = (0..ctx.layers()).collect();
    let sidecar = map_sidecar(map, tile_size, &layers, &frames, panorama_file.as_deref());
    std::fs::write(folder.join("map.json"), sidecar)
        .map_err(|error| format!("cannot write {}: {error}", folder.display()))?;
    Ok(format!(
        "{} layer files in {}",
        passes.len() + frames.values().map(|&n| n as usize - 1).sum::<usize>(),
        folder.display()
    ))
}

/// Draws `map` into one full-size image and writes it to `output`; returns
/// the size summary for the progress line.
fn render_map(
    options: &Options,
    files: &dyn GameFiles,
    game: &LoadedGame,
    input: &MapInput,
    title: &TitleInfo,
    output: &Path,
) -> Result<String, String> {
    let (map, assets, map_id) = (input.map, input.assets, input.id);
    // The tile size and sprite cut are the game's settings, not the map's.
    let tile_size = game.tile_size;

    let full_width = map.width.saturating_mul(tile_size);
    let full_height = map.height.saturating_mul(tile_size);
    if full_width == 0 || full_height == 0 {
        return Err(format!("map is empty ({}x{} tiles)", map.width, map.height));
    }
    let mut fb = FrameBuffer::new(full_width, full_height);
    // The panorama lies beneath the ground tiles, so only the passes that
    // draw layer 0 show it.
    let panorama = matches!(options.pass, Pass::All | Pass::Ground | Pass::Layer(0))
        .then(|| load_panorama(files, game, map_id))
        .flatten()
        .map(|(texture, scroll_flag, _)| (texture, scroll_flag));
    let ctx = PassContext::new(
        map,
        assets,
        tile_size,
        options.autotile_frame,
        game.system_info.character_settings.diagonal_sprites,
        panorama,
    );
    let layers = ctx.layers();
    draw_split_pass(&mut fb, SplitPass::Panorama, &ctx);

    // A title map shows the game's title artwork under whatever tiles it has.
    let capture = title.capture.as_deref();
    let mut title_drawn = title.is_map && draw_title_graphic(&mut fb, files, capture);

    match options.pass {
        Pass::All => draw_all(&mut fb, &ctx, options.events),
        Pass::Ground => draw_ground(&mut fb, &ctx, StarFilter::NonStarOnly),
        Pass::Overhead => draw_ground(&mut fb, &ctx, StarFilter::StarOnly),
        Pass::Layer(layer) => {
            if layer >= layers {
                return Err(format!("map has {layers} layers; no layer {layer}"));
            }
            let view = ctx.view(options.autotile_frame);
            for filter in [StarFilter::NonStarOnly, StarFilter::StarOnly] {
                render_layer(&mut fb, &ctx.camera, &view, layer, filter);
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
        draw_collision(&mut fb, map, assets, tile_size);
    }
    if options.grid {
        draw_grid(&mut fb, tile_size);
    }

    save_frame(&fb, output)?;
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

/// Calls `work(&state, index)` for every index in `0..count` on up to `jobs` threads and
/// returns the results in index order. Each thread builds its own `state` with `init`, so the
/// state (an engine host, say) never crosses threads.
fn for_each_index<S, R: Send>(
    count: usize,
    jobs: usize,
    init: impl Fn() -> S + Sync,
    work: impl Fn(&S, usize) -> R + Sync,
) -> Vec<R> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let worker = || {
        let state = init();
        let mut done = Vec::new();
        loop {
            let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if index >= count {
                return done;
            }
            done.push((index, work(&state, index)));
        }
    };
    let threads = jobs.clamp(1, count.max(1));
    let mut done: Vec<(usize, R)> = if threads == 1 {
        worker()
    } else {
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..threads).map(|_| scope.spawn(worker)).collect();
            handles
                .into_iter()
                .flat_map(|handle| handle.join().expect("an export worker panicked"))
                .collect()
        })
    };
    done.sort_unstable_by_key(|(index, _)| *index);
    done.into_iter().map(|(_, result)| result).collect()
}

/// Exports the map at `path` (flat, with events, and split) into `folder`; returns the summary
/// for the progress line.
fn export_map(
    options: &Options,
    files: &dyn GameFiles,
    game: &LoadedGame,
    folder: &Path,
    path: &str,
) -> Result<String, String> {
    let stem = Path::new(path)
        .file_stem()
        .map_or_else(|| path.to_owned(), |s| s.to_string_lossy().into_owned());
    let output = folder.join(format!("{stem}.png"));
    let bytes = files
        .read(path)
        .ok_or_else(|| "cannot read the file".to_owned())?;
    let map = WolfMap::from_bytes(&bytes).map_err(|error| format!("cannot parse: {error:?}"))?;
    if map.width == 0 || map.height == 0 {
        // A deleted editor placeholder, not a failure.
        return Ok("skipped (empty 0x0 map)".to_owned());
    }
    let map_id = resolve_map_id(files, path);
    let title = TitleInfo::new(options, path);
    // The clean tilemap, then the event layer on top of it when the map has events.
    let clean = Options {
        events: false,
        ..options.clone()
    };
    let assets = load_assets(files, &map, game.tile_size);
    let input = MapInput {
        map: &map,
        assets: &assets,
        id: map_id,
    };
    let mut summary = render_map(&clean, files, game, &input, &title, &output)?;
    if !map.events.is_empty() {
        let with_events = Options {
            events: true,
            ..options.clone()
        };
        let events_output = folder.join(format!("{stem}_events.png"));
        render_map(&with_events, files, game, &input, &title, &events_output)?;
        summary.push_str(&format!(" (+ {})", events_output.display()));
    }
    if options.split && !title.is_map {
        let layers = folder.join("layers").join(&stem);
        let split = render_split(options, files, game, &input, &layers)?;
        summary.push_str(&format!(" (+ {split})"));
    }
    Ok(summary)
}

/// Exports every map in `MapData/` into one folder; empty placeholder maps are
/// skipped, and maps that fail are reported and make the run fail at the end.
fn run_all(options: &Options, files: &dyn GameFiles) -> Result<(), String> {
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
    let jobs = options.jobs.unwrap_or_else(|| {
        std::thread::available_parallelism().map_or(1, |cores| cores.get().min(MAX_DEFAULT_JOBS))
    });
    let outcomes = for_each_index(
        paths.len(),
        jobs,
        || {
            let files = open_dir_files(&options.data_dir);
            let game = AssetLoader::load_from(Some(files.clone()));
            (files, game)
        },
        |(files, game), index| {
            let path = &paths[index];
            let stem = Path::new(path)
                .file_stem()
                .map_or_else(|| path.clone(), |s| s.to_string_lossy().into_owned());
            let progress = format!(
                "[{}/{}] {}",
                index + 1,
                paths.len(),
                folder.join(format!("{stem}.png")).display()
            );
            let outcome = export_map(options, &**files, game, &folder, path);
            match &outcome {
                Ok(summary) => println!("{progress}: {summary}"),
                Err(message) => eprintln!("{progress}: error: {message}"),
            }
            outcome.is_ok()
        },
    );
    let failed = outcomes.iter().filter(|ok| !**ok).count();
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
    game_data::require_complete(&game, &options.data_dir)?;
    let Some(map_arg) = options.map.as_deref().filter(|_| !options.all) else {
        return run_all(options, &*files);
    };
    let (map, map_id) = load_map_arg(&*files, map_arg)?;
    let output = options
        .output
        .clone()
        .unwrap_or_else(|| default_output(options, map_arg));
    let title = TitleInfo::new(options, map_arg);
    let assets = load_assets(&*files, &map, game.tile_size);
    let input = MapInput {
        map: &map,
        assets: &assets,
        id: map_id,
    };
    let summary = render_map(options, &*files, &game, &input, &title, &output)?;
    println!("{}: {summary}", output.display());
    if options.split && !title.is_map {
        let stem = output
            .file_stem()
            .map_or_else(|| map_arg.to_owned(), |s| s.to_string_lossy().into_owned());
        let folder = output
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("layers")
            .join(stem);
        println!(
            "{}",
            render_split(options, &*files, &game, &input, &folder)?
        );
    }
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

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashMap};

    use super::*;
    use wolf_core::collision::{BASE_TILE_SLOT_OFFSET, NO_TILE};
    use wolf_parsers::map::{WolfEventPage, WolfMapEvent};
    use wolf_parsers::tileset::passability::STAR_ABOVE;
    use wolf_parsers::{WolfString, WolfTileSet};

    const TILE: u32 = 4;
    /// Base tiles 2 and 4 are drawn above characters.
    const STAR_TILES: [u32; 2] = [2, 4];

    fn tileset() -> WolfTileSet {
        let mut passability_flags = vec![0; BASE_TILE_SLOT_OFFSET + 8];
        for tile in STAR_TILES {
            passability_flags[BASE_TILE_SLOT_OFFSET + tile as usize] = STAR_ABOVE;
        }
        WolfTileSet {
            name: WolfString::new("test"),
            base_tileset_file: WolfString::default(),
            auto_tile_files: Vec::new(),
            tag_numbers: Vec::new(),
            passability_flags,
            past_end_passes: false,
        }
    }

    /// One row of 8 base tiles: white, green, blue, red, then half blue (the rest transparent).
    fn tiles_texture() -> Texture {
        let width = 8 * TILE;
        let pixels = (0..TILE)
            .flat_map(|y| {
                (0..width).map(move |x| match x / TILE {
                    0 => Color::WHITE,
                    1 => Color::GREEN,
                    2 => Color::BLUE,
                    3 => Color::RED,
                    4 if y < TILE / 2 => Color::rgba(0, 0, 255, 128),
                    _ => Color::TRANSPARENT,
                })
            })
            .collect();
        Texture::from_rgba(width, TILE, pixels).unwrap()
    }

    fn assets() -> MapAssets {
        MapAssets {
            tileset: tileset(),
            base_texture: tiles_texture(),
            autotile_textures: Vec::new(),
            event_textures: HashMap::new(),
        }
    }

    fn page(graphic_tile_id: i32) -> WolfEventPage {
        WolfEventPage {
            graphic_tile_id,
            graphic_name: WolfString::default(),
            direction: 2,
            frame: 1,
            opacity: 255,
            render_mode: 0,
            trigger_type: 0,
            condition_operators: [0x20; 4],
            condition_variables: [0; 4],
            condition_values: [0; 4],
            movement_settings: [3; 3],
            move_type: 0,
            flags: 0x23,
            route_flags: 0,
            route: Vec::new(),
            commands: Vec::new(),
            shadow_graphic: 0,
            contact_width: 0,
            contact_height: 0,
            extra_settings: Vec::new(),
        }
    }

    /// 6 x 4 tiles in 3 layers: white ground, a row of star and plain tiles on layer 1, star tiles
    /// on layer 2 (empty when `empty_top`), and one event drawn as base tile 3 at (1, 2).
    fn map(empty_top: bool) -> WolfMap {
        let ground = vec![1; 24];
        let middle: Vec<u32> = (0..24).map(|i| [NO_TILE, 2, 3, NO_TILE][i % 4]).collect();
        let top: Vec<u32> = (0..24)
            .map(|i| if empty_top || i % 5 != 0 { NO_TILE } else { 4 })
            .collect();
        WolfMap {
            is_utf8: true,
            version: 0x67,
            name: WolfString::default(),
            tileset_id: 0,
            width: 6,
            height: 4,
            layer_count: 3,
            tiles: [ground, middle, top].concat(),
            events: vec![WolfMapEvent {
                id: 7,
                name: WolfString::new("chest \"A\""),
                x: 1,
                y: 2,
                pages: vec![page(4)],
            }],
            footer_byte: 0x66,
        }
    }

    #[test]
    fn split_passes_stack_in_the_combined_order() {
        use SplitPass::{Collision, Events, Layer, Overhead, Panorama};
        assert_eq!(
            split_passes(3, true, true),
            vec![
                Panorama,
                Layer(0),
                Layer(1),
                Layer(2),
                Events,
                Overhead,
                Collision
            ]
        );
        assert_eq!(
            split_passes(2, false, false),
            vec![Layer(0), Layer(1), Overhead, Collision]
        );
    }

    #[test]
    fn stacked_split_passes_equal_the_combined_render() {
        let (map, assets) = (map(false), assets());
        let ctx = PassContext::new(&map, &assets, TILE, 0, false, None);
        let (width, height) = (6 * TILE, 4 * TILE);
        let mut combined = FrameBuffer::new(width, height);
        draw_all(&mut combined, &ctx, true);
        let mut stacked = FrameBuffer::new(width, height);
        for pass in split_passes(3, false, true) {
            if pass == SplitPass::Collision {
                continue;
            }
            let mut layer = transparent(width, height);
            draw_split_pass(&mut layer, pass, &ctx);
            for (dest, src) in stacked.pixels.iter_mut().zip(&layer.pixels) {
                *dest = src.blend_over(*dest);
            }
        }
        assert_eq!(stacked.pixels, combined.pixels);
    }

    #[test]
    fn a_transparent_pass_leaves_untouched_pixels_clear() {
        let (map, assets) = (map(true), assets());
        let ctx = PassContext::new(&map, &assets, TILE, 0, false, None);
        let mut fb = transparent(6 * TILE, 4 * TILE);
        draw_split_pass(&mut fb, SplitPass::Layer(2), &ctx);
        assert!(fb.pixels.iter().all(|pixel| pixel.a == 0));
    }

    #[test]
    fn preview_fits_in_1024() {
        assert_eq!(preview_size(2080, 2080), (1024, 1024));
        assert_eq!(preview_size(1440, 2096), (703, 1024));
        assert_eq!(preview_size(640, 480), (640, 480));
        let fb = FrameBuffer::new(2048, 4);
        let small = preview(&fb);
        assert_eq!((small.width, small.height), (1024, 2));
    }

    #[test]
    fn sidecar_lists_layers_frames_and_events() {
        let frames = BTreeMap::from([(1, 3)]);
        let json = map_sidecar(&map(false), TILE, &[0, 1, 2], &frames, None);
        for part in [
            "\"width\":6",
            "\"height\":4",
            "\"tile_size\":4",
            "\"layers\":[0,1,2]",
            "\"autotile_frames\":{\"1\":3}",
            "\"panorama\":null",
            "\"events\":[{\"id\":7,\"name\":\"chest \\\"A\\\"\",\"x\":1,\"y\":2,\"pages\":1}]",
        ] {
            assert!(json.contains(part), "{part} not in {json}");
        }
    }

    #[test]
    fn workers_handle_every_index_once_and_return_results_in_order() {
        let seen = std::sync::Mutex::new(Vec::new());
        let results = for_each_index(
            20,
            4,
            || (),
            |(), index| {
                seen.lock().unwrap().push(index);
                index * 10
            },
        );
        assert_eq!(results, (0..20).map(|i| i * 10).collect::<Vec<_>>());
        let mut seen = seen.into_inner().unwrap();
        seen.sort_unstable();
        assert_eq!(seen, (0..20).collect::<Vec<_>>());
    }

    #[test]
    fn each_worker_builds_its_own_state_and_never_more_than_the_job_count() {
        let built = std::sync::atomic::AtomicUsize::new(0);
        for_each_index(
            50,
            3,
            || built.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
            |_, _| (),
        );
        let built = built.into_inner();
        assert!((1..=3).contains(&built), "{built} workers");
        // Fewer items than jobs: no idle worker is built.
        let built = std::sync::atomic::AtomicUsize::new(0);
        for_each_index(
            2,
            8,
            || built.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
            |_, _| (),
        );
        assert!(built.into_inner() <= 2);
    }

    #[test]
    fn jobs_option_is_parsed_and_zero_is_rejected() {
        let parse = |args: &[&str]| parse_args(args.iter().map(|a| (*a).to_owned()));
        assert_eq!(parse(&["--all", "--jobs", "3"]).unwrap().jobs, Some(3));
        assert_eq!(parse(&["--all"]).unwrap().jobs, None);
        assert!(parse(&["--all", "--jobs", "0"]).is_err());
        assert!(parse(&["--all", "--jobs", "x"]).is_err());
    }
}
