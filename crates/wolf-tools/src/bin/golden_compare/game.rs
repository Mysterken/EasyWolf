//! Booting the engine for a replay and bringing it to the script's first tick.

use crate::collect::BurstMatch;
use crate::options::Options;
use crate::oracle::OracleResult;
use crate::script::{CheckpointSpec, Step};
use crate::state::StateCheckpoint;
use crate::tapes::lead_ticks;
use crate::timeline::TimelineAudio;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use wolf_core::clock_tape::ClockTapeStats;
use wolf_core::{MemorySaves, RecordingAudio, SaveFiles, TapeAlignment};
use wolf_host::library::load_game_fonts;
use wolf_host::{AssetLoader, EngineHost, MemoryGameFolder, open_dir_files};
use wolf_tools::game_data;
use wolf_tools::golden_support::frame_image;
use wolf_tools::golden_support::gpu_parity::Parity;

/// The most ticks the replay waits for a first picture.
pub(crate) const SYNC_LIMIT: u32 = 600;

/// Ticks the replay runs after its first picture before the script's clock starts.
/// The native clock starts when the capture driver's polling sees the window's first
/// picture, a few frames after it is drawn; the animation counters (water autotiles)
/// had run that much longer. A sweep (`--pre-ticks`) found 10..=20 ticks make the Sample
/// Game's and the v3 sample's first map match the native frame exactly (0 px), and 0..=6
/// and 30..=90 not; 15 is the middle. It moves no checkpoint of the v2 game (map-bound
/// animations start on arrival) and the UTF-8 3.x game's static scenes. A recording that
/// saw the game boot says where its clock starts instead ([`recorded_start`](crate::tapes::recorded_start)).
pub(crate) const NATIVE_SYNC_LAG_TICKS: u32 = 15;

pub(crate) struct Replay {
    /// Oracle steps the script has.
    pub(crate) oracle_steps: usize,
    /// Ticks the replay ran before its clock started (the first picture).
    pub(crate) sync: u32,
    pub(crate) oracles: Vec<OracleResult>,
    pub(crate) checkpoints: Vec<(CheckpointSpec, image::RgbaImage, String)>,
    /// The checkpoint's best pair against its native burst, in step with `checkpoints`
    /// (`None`: no burst, the single-frame rule).
    pub(crate) bursts: Vec<Option<Step<BurstMatch>>>,
    /// The characters on screen at each checkpoint, in step with `checkpoints`.
    pub(crate) characters: Vec<Vec<Character>>,
    /// Both rasterizers' frames at each checkpoint, by name; empty without `--compare-gpu`.
    pub(crate) parity: Vec<(String, Parity)>,
    pub(crate) ticks: u64,
    /// `(consumed, total, fallbacks)` of the rng tape, at the end of the main replay.
    pub(crate) tape: Option<(usize, usize, usize)>,
    /// Where the rng tape's order and the main replay's rolls came apart.
    pub(crate) alignment: Option<TapeAlignment>,
    pub(crate) clock: Option<ClockTapeStats>,
    /// The `--state-json` snapshots, one per checkpoint reached.
    pub(crate) states: Vec<StateCheckpoint>,
    /// The main replay's audio calls, when `--audio-json` asked for them.
    pub(crate) audio: Option<TimelineAudio>,
}

/// A character on screen: its sprite's box in frame pixels and a description.
pub(crate) struct Character {
    pub(crate) bounds: (i32, i32, i32, i32),
    pub(crate) text: String,
}

/// The characters the host draws now: the map events with a graphic, then the hero.
pub(crate) fn characters_at(host: &EngineHost) -> Vec<Character> {
    use wolf_render::{EntityGraphic, RenderEntity};
    let scale = host.presentation().width as f32 / host.framebuffer.width.max(1) as f32;
    let tile_size = host.tile_size();
    let tile = i32::try_from(tile_size).unwrap_or(i32::MAX);
    let diagonal = host.events.character_settings.diagonal_sprites;
    let describe = |label: String, entity: &RenderEntity, half: String| {
        let [left, top, right, bottom] = entity.world_bounds(tile_size);
        #[allow(clippy::cast_possible_truncation)]
        let frame = |world: f32, camera: f32| ((world - camera) * scale).round() as i32;
        let bounds = (
            frame(left, host.camera().x),
            frame(top, host.camera().y),
            frame(right, host.camera().x),
            frame(bottom, host.camera().y),
        );
        let graphic = match entity.graphic {
            EntityGraphic::Sheet { column, facing, .. } => {
                format!("facing {facing:?} column {column}")
            }
            EntityGraphic::Tile(id) => format!("tile chip {id}"),
        };
        let text = format!(
            "{label}: {graphic}, half {half}, tile top y {}, drawn y {}..{} (frame px)",
            frame(entity.world_y - entity.lift, host.camera().y),
            bounds.1,
            bounds.3
        );
        Character { bounds, text }
    };
    let mut found = Vec::new();
    for (index, event) in host.map.events.iter().enumerate() {
        let Some(page) = host
            .events
            .shown_page_index(event)
            .and_then(|page| event.pages.get(page))
        else {
            continue;
        };
        let actor = host.events.actors.get(index);
        let Some(entity) = RenderEntity::from_event_page(
            event,
            page,
            actor,
            host.event_textures(),
            host.shadow_textures(),
            tile_size,
        ) else {
            continue;
        };
        let entity = entity.with_diagonal_sprites(diagonal);
        let sheet = actor.map_or(page.graphic_name.as_str(), |a| a.sprite_name(page));
        let half = actor.map_or_else(String::new, |a| {
            let at = a.body.position();
            format!("({}, {})", at.x, at.y)
        });
        found.push(describe(
            format!(
                "event {} {:?} sheet {sheet:?}",
                event.id,
                event.name.as_str()
            ),
            &entity,
            half,
        ));
    }
    if let Some(texture) = &host.player_texture() {
        let hero = &host.events.hero;
        let entity = RenderEntity::player(&host.player, texture, tile_size)
            .with_rest_pattern(hero.pattern)
            .with_diagonal_sprites(diagonal)
            .with_lift_and_shadow(hero.lift(tile), None);
        let at = host.player.position();
        found.push(describe(
            "hero".to_owned(),
            &entity,
            format!("({}, {})", at.x, at.y),
        ));
    }
    found
}

pub(crate) fn boot(data_dir: &Path, locale: wolf_core::HostLocale) -> Result<EngineHost, String> {
    let audio = RecordingAudio::new();
    let files = open_dir_files(data_dir);
    let loaded = AssetLoader::load_from(Some(Arc::clone(&files)));
    game_data::require_complete(&loaded, data_dir)?;
    let mut host = EngineHost::new(loaded);
    host.set_audio(Box::new(audio));
    // The host the goldens were captured on: English unless their host stamp says otherwise.
    host.set_host_locale(locale);
    load_game_fonts(&mut host, Some(data_dir));
    host.use_high_res_ui();
    // Game.exe names the pad buttons in this machine's system language.
    host.set_system_language(wolf_host::system_language::system_default_language());
    // Game.exe walks in the unit of Game.dat's settings byte 8; the
    // whole-tile default would put a half-tile start on the wrong rows.
    host.use_game_step_unit();
    // Game.exe shows its input box and waits on it; without this the host
    // answers a keyboard input at once and never draws the box.
    host.interactive_text_input = true;
    Ok(host)
}

/// The mean of R, G and B over every 8th pixel in each direction: the capture
/// driver's "is there a picture yet" measure of the native window.
pub(crate) fn mean_level(image: &image::RgbaImage) -> f64 {
    let (mut sum, mut count) = (0u64, 0u64);
    for y in (0..image.height()).step_by(8) {
        for x in (0..image.width()).step_by(8) {
            let pixel = image.get_pixel(x, y);
            sum += u64::from(pixel[0]) + u64::from(pixel[1]) + u64::from(pixel[2]);
            count += 1;
        }
    }
    sum as f64 / (3 * count.max(1)) as f64
}

/// Ticks before the first frame with a picture (mean level above 0.5), at most
/// `SYNC_LIMIT`. The capture driver starts the script's clock at the native
/// window's first such frame, so the replay starts its own there too: both then
/// count from the game's first drawn frame, and animation phases agree.
pub(crate) fn sync_first_frame(host: &mut EngineHost) -> u32 {
    for tick in 0..SYNC_LIMIT {
        host.render();
        if mean_level(&frame_image(host.presentation())) > 0.5 {
            return tick;
        }
        host.step();
    }
    SYNC_LIMIT
}

/// The host a replay starts its script with: booted, with the saves and the rng tape in place,
/// and run past the first picture to the script's clock ([`lead_ticks`]). The main and the shadow replay both start
/// here, so they draw the same numbers. Only the main replay passes `audio`. Also returns the ticks to the first picture.
pub(crate) fn start_host(
    data_dir: &Path,
    saves: MemorySaves,
    options: &Options,
    audio: Option<&TimelineAudio>,
) -> Step<(EngineHost, u32)> {
    let mut host = boot(data_dir, options.host.get())?;
    // Before the first tick, so that the title's sounds are on the list.
    if let Some(audio) = audio {
        host.set_audio(Box::new(audio.clone()));
    }
    if let Some(mode) = options.picture_text {
        host.fonts.borrow().set_picture_text(mode);
    }
    // The folder an event lists has to show the seed's files too, as the game folder of a
    // player does; commands 220..222 use `saves`, which the replay reads back.
    let folder = Rc::new(MemoryGameFolder::new(host.files.clone()));
    for file in saves.list("Save") {
        if let Some(bytes) = saves.file(&file.name) {
            folder.write(&file.name, &bytes);
        }
    }
    host.set_game_folder(folder);
    host.set_save_files(Rc::new(saves));
    // Before the first tick: boot and title draws are on the tape too.
    if let Some(tape) = &options.tape {
        host.events.world.set_random_tape(tape.random());
        host.events
            .world
            .random()
            .set_tape_held(tape.held_ms.is_some());
    }
    if let Some(clock) = &options.clock {
        host.events.world.set_clock_tape(clock.clone());
    }
    let sync = sync_first_frame(&mut host);
    for _ in 0..lead_ticks(options, sync) {
        host.step();
    }
    Ok((host, sync))
}

/// Whether the game at `data_dir` draws its pictures (and so scales its frame) bilinearly: the
/// picture draw mode of its Game.dat settings. A game without a readable one is point sampled.
pub(crate) fn picture_draw_is_bilinear(data_dir: &Path) -> bool {
    let files = open_dir_files(data_dir);
    ["BasicData/Game.dat", "Game.dat"]
        .iter()
        .find_map(|path| files.read(path))
        .and_then(|bytes| wolf_parsers::WolfGameDat::from_bytes(&bytes).ok())
        .is_some_and(|game| wolf_core::SystemInfo::from_game_dat(&game).picture_bilinear)
}
