//! Compares the opcode torture map's results in `EasyWolf` against a save written by Windows
//! `Game.exe` after the same run (`tools/build_opcode_torture_map.py`).
//!
//! ```text
//! cargo run --release -p wolf-host --example compare_torture_save -- \
//!     --data-dir <DIR> --save <SaveData01.sav> [--ticks N|auto] [--mouse X,Y] [--full-state] \
//!     [--cross-load <SaveData02.sav>]
//! ```
//!
//! Boots `<DIR>` (a game's `Data` folder) headless with the system fonts (where available), steps
//! `N` ticks (default 60) so the map's auto-start `TortureRunner` event completes (`--ticks auto`
//! steps until no event runs, at most 600 ticks), reads `V[0..400]` and `S[0..10]` of the save
//! (`NativeSave::get_int`, `NativeSave::get_string`) and of the engine, and prints every index
//! that differs as `(index, easywolf, native)`, then the non-zero numbers of the native save.
//! The pointer is placed at `--mouse X,Y` (signed), else where the native save captured it (the
//! `-544353733` sentinel (legacy `0x544D5345` also accepted) found at any slot `V[k]` with `k` in `0..398`, scanned from the top down,
//! then X and Y in `V[k+1]` and `V[k+2]`; e.g. `V[1..=3]` right after a batch's probe slots, or
//! `V[397..=399]` on older saves), so system variables 71 and 72 and command 124's mouse fields
//! match the native run.
//! With `--full-state` it also compares the native state stream (`NativeSave::native_state`,
//! `native_tail`, `screen_tone`, `map_zoom`) against the engine, printing each mismatch as
//! `STATE differs: ...`: the map ID, the hero (half-tile position, facing, opacity, move speed),
//! each map event (position, facing, erased, opacity, move speed), the pictures (by ID: look,
//! anchor, blend, scroll link, Z order), the screen tone and the map zoom. The play time and
//! frame counters are volatile and skipped. Without the flag the output is unchanged.
//! `--full-state` also compares event 0's self variables (`Self[0..10]`, when the save holds
//! them), the common events' self variables the save holds (`C[0..5]` numbers, `C[5..10]`
//! strings), the followers (half-tile position, facing, opacity) and the map's tiles (at most the
//! first few differing `(layer, x, y)` cells are printed).
//! `--cross-load <FILE>` loads that native save into the engine right after boot (through the
//! game's own load command, `220`, from a slot file held in memory), settles the load's screen
//! transition, then steps `--ticks`: Native -> `EasyWolf` parity. The settling steps are not counted
//! in the reported tick total.
//! Exits `0` when all match and `1` when any differ or an argument or file is bad.

use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;

use wolf_core::interpreter::OPCODE_SAVE_LOAD;
use wolf_core::save::{
    DEFAULT_SAVE_PATH, NativeCharacter, NativePicture, NativeSave, NativeState, NativeTail,
    StateError, save_file_name,
};
use wolf_core::screen::ScreenTone;
use wolf_core::variables::{COMMON_SELF_STRINGS, CommonSelves, EventScope};
use wolf_core::{MapTiles, MemorySaves, SaveFiles};
use wolf_host::{AssetLoader, EngineHost, open_dir_files};
use wolf_parsers::EventCommand;

/// Number variables compared, `V[0..NUMBERS]`.
const NUMBERS: u32 = 400;
/// String variables compared, `S[0..STRINGS]`.
const STRINGS: u32 = 10;
/// Ticks stepped when `--ticks` is absent.
const DEFAULT_TICKS: usize = 60;
/// Most ticks `--ticks auto` steps.
const AUTO_TICKS_CAP: usize = 600;
/// Variable id of `V[0]` in a native save (`V[n]` is `NUMBER_VAR_BASE + n`).
const NUMBER_VAR_BASE: i32 = 2_000_000;
/// The sentinel's value. Negative because command 121 decodes operands `>= 1_000_000` as
/// variable references, so a positive value this large would not store as a literal.
const MOUSE_SENTINEL: i32 = -544_353_733;
/// The sentinel older saves hold, `0x544D5345` (`"TMSE"`).
const LEGACY_MOUSE_SENTINEL: i32 = 0x544D_5345;

/// How many ticks to step.
#[derive(Clone, Copy)]
enum Ticks {
    Fixed(usize),
    Auto,
}

struct Args {
    data_dir: PathBuf,
    save: PathBuf,
    ticks: Ticks,
    mouse: Option<(i32, i32)>,
    full_state: bool,
    cross_load: Option<PathBuf>,
}

fn parse_mouse(text: &str) -> Result<(i32, i32), String> {
    let bad = || "--mouse needs X,Y as whole numbers".to_owned();
    let (x, y) = text.split_once(',').ok_or_else(bad)?;
    Ok((
        x.trim().parse().map_err(|_| bad())?,
        y.trim().parse().map_err(|_| bad())?,
    ))
}

fn parse_args(args: &[String]) -> Result<Args, String> {
    let (mut data_dir, mut save, mut ticks, mut mouse, mut full_state, mut cross_load) =
        (None, None, Ticks::Fixed(DEFAULT_TICKS), None, false, None);
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let mut value = |name: &str| {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match flag.as_str() {
            "--data-dir" => data_dir = Some(PathBuf::from(value("--data-dir")?)),
            "--save" => save = Some(PathBuf::from(value("--save")?)),
            "--ticks" => {
                let text = value("--ticks")?;
                ticks = if text == "auto" {
                    Ticks::Auto
                } else {
                    Ticks::Fixed(
                        text.parse()
                            .map_err(|_| "--ticks needs a whole number or auto".to_owned())?,
                    )
                };
            }
            "--mouse" => mouse = Some(parse_mouse(&value("--mouse")?)?),
            "--full-state" => full_state = true,
            "--cross-load" => cross_load = Some(PathBuf::from(value("--cross-load")?)),
            other => return Err(format!("unknown argument {other}")),
        }
    }
    Ok(Args {
        data_dir: data_dir.ok_or("--data-dir <DIR> is required")?,
        save: save.ok_or("--save <SaveData01.sav> is required")?,
        ticks,
        mouse,
        full_state,
        cross_load,
    })
}

/// Prints a `STATE differs:` line when `ours` and `native` are not equal; 1 for a difference.
fn check<T: PartialEq + std::fmt::Debug>(what: &str, ours: T, native: T) -> usize {
    if ours == native {
        0
    } else {
        println!("STATE differs: {what}: (easywolf {ours:?}, native {native:?})");
        1
    }
}

/// Compares the engine's map, hero, map events, pictures, screen tone and map zoom with the save's
/// state stream; the number of differences.
fn compare_full_state(host: &EngineHost, save: &NativeSave) -> usize {
    let mut differing = 0usize;
    match save.native_state() {
        Ok(native) => {
            differing += compare_map_and_actors(host, &native);
        }
        Err(StateError::UnsupportedVersion(magic)) => {
            println!("STATE skipped: layout of version {magic:#x} is not decoded");
        }
        Err(error) => {
            println!("STATE differs: native_state: {error}");
            differing += 1;
        }
    }
    match save.native_tail() {
        Ok(tail) => differing += compare_pictures(host, &tail),
        Err(StateError::UnsupportedVersion(_)) => {}
        Err(error) => {
            println!("STATE differs: native_tail: {error}");
            differing += 1;
        }
    }
    differing += compare_self_vars(
        |var| save.get_int(var),
        |var| {
            host.events.world.variables.get_int(
                EventScope {
                    map_id: 0,
                    event_id: 0,
                },
                var,
            )
        },
    );
    // A store a build does not decode holds no common selves to compare.
    if let Ok((_, native)) = save.parse_variables() {
        differing += compare_common_selves(&host.events.world.common_selves, &native);
    }
    if let Some(native) = save.screen_tone() {
        differing += compare_screen_tone(host.events.world.screen_tone, native);
    }
    if let Some(native) = save.map_zoom() {
        differing += check("map zoom", host.events.world.map_zoom, native);
    }
    differing
}

/// Compares two screen tones, ignoring the idle sentinels: the change's frame counters count
/// only while a change runs (`remaining > 0`), the flash's only while a flash draws.
fn compare_screen_tone(ours: ScreenTone, native: ScreenTone) -> usize {
    let (a, b) = (tone_words(&ours), tone_words(&native));
    let mut differing = 0usize;
    // Words 0..9 (current, target, start) and 11..14 (flash color) always count.
    for (name, range) in [
        ("current", 0..3),
        ("target", 3..6),
        ("start", 6..9),
        ("flash color", 11..14),
    ] {
        differing += check(&format!("screen tone {name}"), &a[range.clone()], &b[range]);
    }
    if a[9] > 0 || b[9] > 0 {
        differing += check("screen tone remaining", (a[9], a[10]), (b[9], b[10]));
    }
    if a[14] > 0 || b[14] > 0 {
        differing += check(
            "screen tone flash remaining",
            (a[14], a[15]),
            (b[14], b[15]),
        );
    }
    differing
}

/// The 16 little-endian words of a tone, in field order.
fn tone_words(tone: &ScreenTone) -> [i16; 16] {
    let raw = tone.to_raw();
    std::array::from_fn(|i| i16::from_le_bytes([raw[2 * i], raw[2 * i + 1]]))
}

fn compare_map_and_actors(host: &EngineHost, native: &NativeState) -> usize {
    let mut differing = 0usize;
    differing += check(
        "map id",
        i64::from(host.events.map_id),
        i64::from(native.map.id),
    );
    let hero = &native.hero;
    let at = host.player.position();
    differing += check("hero half-tile", (at.x, at.y), hero.half_tile);
    differing += check(
        "hero facing",
        i16::from(host.player.facing as u8),
        hero.direction,
    );
    differing += check("hero opacity", host.events.hero.opacity, hero.opacity);
    differing += check("hero move speed", host.player.move_speed, hero.move_speed);
    for event in &native.map.events {
        let Ok(id) = u32::try_from(event.id) else {
            continue;
        };
        let Some(actor) = host
            .events
            .actors
            .iter()
            .find(|actor| actor.event_id == Some(id))
        else {
            println!("STATE differs: event {id}: missing in easywolf");
            differing += 1;
            continue;
        };
        let at = actor.body.position();
        let label = |field: &str| format!("event {id} {field}");
        differing += check(&label("half-tile"), (at.x, at.y), event.half_tile);
        differing += check(
            &label("direction"),
            i16::from(actor.body.facing as u8),
            event.direction,
        );
        // The torture runner (event 0) saves with a common event 220 just before its
        // "erase event" (173, -1, 0) runs in the same tick: erased here, still alive natively.
        let runner_save_race = id == 0 && actor.is_erased() && !event.erased;
        if !runner_save_race {
            differing += check(&label("erased"), actor.is_erased(), event.erased);
            differing += check(&label("opacity"), actor.opacity, event.opacity);
        }
        differing += check(&label("move speed"), actor.move_speed, event.move_speed);
    }
    let ours: Vec<FollowerView> = (0..native.followers.len())
        .map(|slot| follower_view(host, slot))
        .collect();
    differing += compare_followers(&ours, &native.followers);
    if let Some(tiles) = native.tiles.as_ref() {
        let grid = &host.events.world.map_info.grid;
        let ours = u32::try_from(grid.size.0)
            .ok()
            .zip(u32::try_from(grid.size.1).ok())
            .zip(u32::try_from(grid.layers).ok())
            .and_then(|((w, h), layers)| MapTiles::from_rows((w, h, layers), &grid.tiles));
        differing += compare_tiles(ours.as_ref(), tiles);
    }
    differing
}

/// Self variables compared on event 0, `Self[0..SELF_VARS]` (raw ids `1_000_000..`).
const SELF_VARS: i32 = 10;
/// Raw id of `Self[0]` of the running event.
const SELF_VAR_BASE: i32 = 1_000_000;

/// Compares `Self[0..10]` of event 0: only the variables `native` holds (`Some`) count.
fn compare_self_vars(native: impl Fn(i32) -> Option<i32>, ours: impl Fn(i32) -> i32) -> usize {
    (0..SELF_VARS)
        .filter_map(|n| {
            let var = SELF_VAR_BASE + n;
            native(var).map(|value| check(&format!("Self[{n}]"), ours(var), value))
        })
        .sum()
}

/// Compares the common self variables the save holds (`C[0..5]` numbers, `C[5..10]` strings of
/// each common event it lists) with the engine's; a common event the engine never wrote reads as
/// all 0 and `""`.
fn compare_common_selves(ours: &CommonSelves, native: &CommonSelves) -> usize {
    let mut differing = 0usize;
    let mut ids: Vec<u32> = native.iter().map(|(id, _)| id).collect();
    ids.sort_unstable();
    for id in ids {
        let (Some(native), ours) = (native.get(id), ours.get(id).cloned().unwrap_or_default())
        else {
            continue;
        };
        for slot in 0..10usize {
            let label = format!("common event {id} C[{slot}]");
            differing += if COMMON_SELF_STRINGS.contains(&slot) {
                check(&label, ours.string(slot), native.string(slot))
            } else {
                check(&label, ours.int(slot), native.int(slot))
            };
        }
    }
    differing
}

/// What the comparison reads of an engine follower.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FollowerView {
    half_tile: (i32, i32),
    direction: i16,
    opacity: u8,
}

/// The engine's follower of party slot `slot` (0 for the first follower).
fn follower_view(host: &EngineHost, slot: usize) -> FollowerView {
    let follower = host.player.followers.get(slot);
    let at = follower.map(|follower| follower.position());
    FollowerView {
        half_tile: at.map_or((0, 0), |at| (at.x, at.y)),
        direction: follower.map_or(0, |follower| i16::from(follower.facing as u8)),
        opacity: host
            .events
            .follower_actor(slot)
            .map_or(u8::MAX, |actor| actor.opacity),
    }
}

/// Compares each follower the save holds (party slot 1 first) with the engine's.
fn compare_followers(ours: &[FollowerView], native: &[NativeCharacter]) -> usize {
    let mut differing = 0usize;
    for (slot, native) in native.iter().enumerate() {
        let Some(ours) = ours.get(slot) else {
            println!("STATE differs: follower {}: missing in easywolf", slot + 1);
            differing += 1;
            continue;
        };
        let label = |field: &str| format!("follower {} {field}", slot + 1);
        differing += check(&label("half-tile"), ours.half_tile, native.half_tile);
        differing += check(&label("direction"), ours.direction, native.direction);
        differing += check(&label("opacity"), ours.opacity, native.opacity);
    }
    differing
}

/// Differing cells printed by [`compare_tiles`]; the rest are counted.
const TILE_REPORT_CAP: usize = 5;

/// A map cell whose tile differs: `(layer, x, y, ours, native)`.
type TileDiff = (usize, usize, usize, i32, i32);

/// Every cell of `ours` whose tile differs from `native`'s (the same size), in stream order
/// (layer, column, row).
fn diff_tiles(ours: &MapTiles, native: &MapTiles) -> Vec<TileDiff> {
    let height = usize::try_from(native.size.1).unwrap_or(1).max(1);
    let layer_len = usize::try_from(native.size.0)
        .unwrap_or(1)
        .saturating_mul(height)
        .max(1);
    ours.ids
        .iter()
        .zip(&native.ids)
        .enumerate()
        .filter(|(_, (a, b))| a != b)
        .map(|(i, (&a, &b))| {
            let cell = i % layer_len;
            (i / layer_len, cell / height, cell % height, a, b)
        })
        .collect()
}

/// Compares the engine's map tiles with the save's; the number of differing cells (1 for a
/// size mismatch or a missing grid). Skips a save that holds no tile ids.
fn compare_tiles(ours: Option<&MapTiles>, native: &MapTiles) -> usize {
    if native.ids.is_empty() {
        return 0;
    }
    let Some(ours) = ours else {
        println!("STATE differs: map tiles: missing in easywolf");
        return 1;
    };
    if ours.size != native.size || ours.ids.len() != native.ids.len() {
        return check("map tiles size", ours.size, native.size);
    }
    let cells = diff_tiles(ours, native);
    for &(layer, x, y, a, b) in cells.iter().take(TILE_REPORT_CAP) {
        println!(
            "STATE differs: map tile (layer {layer}, x {x}, y {y}): (easywolf {a}, native {b})"
        );
    }
    if cells.len() > TILE_REPORT_CAP {
        println!(
            "STATE differs: map tiles: {} more cell(s) differ",
            cells.len() - TILE_REPORT_CAP
        );
    }
    cells.len()
}

/// Boots the engine's load of the native save `bytes` as slot 1 through command 220, then steps
/// until the load's screen transition lets the events run again.
fn cross_load(host: &mut EngineHost, bytes: &[u8]) -> Result<(), String> {
    let slot = 1;
    let file = save_file_name(slot, DEFAULT_SAVE_PATH).ok_or("no save file name")?;
    let files = Rc::new(MemorySaves::new());
    if !files.write(&file, bytes) {
        return Err("cannot hold the save in memory".to_owned());
    }
    host.set_save_files(files);
    if host
        .events
        .world
        .saves
        .load(slot, DEFAULT_SAVE_PATH)
        .is_none()
    {
        return Err("not a save the engine can load".to_owned());
    }
    let scope = EventScope {
        map_id: host.events.map_id,
        event_id: 0,
    };
    let load = EventCommand {
        command_type: OPCODE_SAVE_LOAD,
        int_args: vec![1, slot],
        branch_depth: 0,
        str_args: Vec::new(),
        route: None,
    };
    host.events.interpreter.start(scope, &[load]);
    host.step();
    let mut settled = 0usize;
    while host
        .events
        .world
        .screen_transition
        .holds_events(&host.events.world.transition)
    {
        if settled >= AUTO_TICKS_CAP {
            return Err("the load's screen transition never ended".to_owned());
        }
        host.step();
        settled = settled.saturating_add(1);
    }
    Ok(())
}

fn compare_pictures(host: &EngineHost, tail: &NativeTail) -> usize {
    let mut differing = 0usize;
    let ours = host.events.world.pictures.restorable();
    for native in tail.pictures.iter().map(NativePicture::restored) {
        let id = native.id;
        let Some(ours) = ours.iter().find(|picture| picture.id == id) else {
            println!("STATE differs: picture {id}: missing in easywolf");
            differing += 1;
            continue;
        };
        let label = |field: &str| format!("picture {id} {field}");
        let (a, b) = (&ours.look, &native.look);
        differing += check(&label("x"), a.x, b.x);
        differing += check(&label("y"), a.y, b.y);
        differing += check(&label("opacity"), a.opacity, b.opacity);
        differing += check(&label("zoom width"), a.zoom_width, b.zoom_width);
        differing += check(&label("zoom height"), a.zoom_height, b.zoom_height);
        differing += check(&label("angle"), a.angle, b.angle);
        differing += check(&label("color"), a.color, b.color);
        differing += check(&label("free transform"), a.free_transform, b.free_transform);
        differing += check(&label("anchor"), ours.traits.anchor, native.traits.anchor);
        differing += check(&label("blend"), ours.traits.blend, native.traits.blend);
        differing += check(
            &label("link to scroll"),
            ours.traits.link_to_scroll,
            native.traits.link_to_scroll,
        );
        differing += check(&label("z order"), ours.z_order, native.z_order);
    }
    for picture in &ours {
        if !tail.pictures.iter().any(|native| native.id == picture.id) {
            println!("STATE differs: picture {}: missing in native", picture.id);
            differing += 1;
        }
    }
    differing
}

fn run(args: &[String]) -> Result<bool, String> {
    let args = parse_args(args)?;
    if !args.data_dir.is_dir() {
        return Err(format!("{} is not a directory", args.data_dir.display()));
    }
    let bytes =
        std::fs::read(&args.save).map_err(|error| format!("{}: {error}", args.save.display()))?;

    let save = NativeSave::parse(&bytes)
        .map_err(|error| format!("{}: not a native save: {error}", args.save.display()))?;
    let mouse = args.mouse.or_else(|| {
        (0..NUMBERS.saturating_sub(2)).rev().find_map(|slot| {
            let var = NUMBER_VAR_BASE + i32::try_from(slot).ok()?;
            matches!(
                save.get_int(var),
                Some(MOUSE_SENTINEL | LEGACY_MOUSE_SENTINEL)
            )
            .then(|| {
                (
                    save.get_int(var + 1).unwrap_or(0),
                    save.get_int(var + 2).unwrap_or(0),
                )
            })
        })
    });

    let mut host = EngineHost::new(AssetLoader::load_from(Some(open_dir_files(&args.data_dir))));
    #[cfg(not(target_arch = "wasm32"))]
    host.use_system_fonts();
    if let Some(path) = &args.cross_load {
        let loaded = std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
        cross_load(&mut host, &loaded)
            .map_err(|error| format!("--cross-load {}: {error}", path.display()))?;
    }
    let mut stepped = 0usize;
    let limit = match args.ticks {
        Ticks::Fixed(count) => count,
        Ticks::Auto => AUTO_TICKS_CAP,
    };
    while stepped < limit {
        if let Some((x, y)) = mouse {
            host.input.mouse.x = x;
            host.input.mouse.y = y;
            host.input.mouse.inside = true;
        }
        host.step();
        stepped = stepped.saturating_add(1);
        if matches!(args.ticks, Ticks::Auto) && !host.events.is_busy() {
            break;
        }
    }
    let save = save.with_encoding(host.events.world.text_encoding);

    let scope = EventScope {
        map_id: 0,
        event_id: 0,
    };
    let variables = &host.events.world.variables;
    let mut differing = 0usize;
    let mut nonzero = Vec::new();
    for i in 0..NUMBERS {
        let raw = 2_000_000 + i32::try_from(i).unwrap_or(0);
        let ours = variables.get_int(scope, raw);
        let native = save.get_int(raw).unwrap_or(0);
        if native != 0 {
            nonzero.push((i, native));
        }
        if ours != native {
            differing += 1;
            println!("V[{i}] differs: (idx {i}, easywolf {ours}, native {native})");
        }
    }
    for i in 0..STRINGS {
        let raw = 3_000_000 + i32::try_from(i).unwrap_or(0);
        let ours = variables.string(i);
        let native = save.get_string(raw).unwrap_or_default();
        if ours != native {
            differing += 1;
            println!("S[{i}] differs: (idx {i}, easywolf {ours:?}, native {native:?})");
        }
    }
    if args.full_state {
        differing += compare_full_state(&host, &save);
    }
    println!("native non-zero V[i]: {} of {NUMBERS}", nonzero.len());
    for (i, value) in &nonzero {
        println!("  V[{i}] = {value}");
    }
    println!(
        "{differing} difference(s) over V[0..{NUMBERS}] and S[0..{STRINGS}] after {stepped} ticks"
    );
    Ok(differing == 0)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("compare_torture_save: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|arg| (*arg).to_owned()).collect()
    }

    fn base() -> Vec<&'static str> {
        vec!["--data-dir", "Data", "--save", "SaveData01.sav"]
    }

    #[test]
    fn parse_args_defaults_have_no_cross_load() {
        let args = parse_args(&strings(&base())).unwrap();
        assert!(args.cross_load.is_none());
        assert!(!args.full_state);
        assert!(matches!(args.ticks, Ticks::Fixed(DEFAULT_TICKS)));
    }

    #[test]
    fn parse_args_reads_cross_load_full_state_and_auto_ticks() {
        let mut list = base();
        list.extend([
            "--cross-load",
            "SaveData02.sav",
            "--full-state",
            "--ticks",
            "auto",
        ]);
        let args = parse_args(&strings(&list)).unwrap();
        assert_eq!(args.cross_load, Some(PathBuf::from("SaveData02.sav")));
        assert!(args.full_state);
        assert!(matches!(args.ticks, Ticks::Auto));
        assert_eq!(args.save, PathBuf::from("SaveData01.sav"));
    }

    #[test]
    fn parse_args_rejects_a_cross_load_without_a_file_and_bad_ticks() {
        let mut list = base();
        list.push("--cross-load");
        assert_eq!(
            parse_args(&strings(&list)).err().as_deref(),
            Some("--cross-load needs a value")
        );
        let mut list = base();
        list.extend(["--ticks", "soon"]);
        assert!(parse_args(&strings(&list)).is_err());
    }

    #[test]
    fn self_vars_count_only_what_the_save_holds() {
        // The save holds Self[1] and Self[2]; the engine agrees on the first only.
        let native = |var: i32| match var - SELF_VAR_BASE {
            1 => Some(7),
            2 => Some(9),
            _ => None,
        };
        let ours = |var: i32| if var - SELF_VAR_BASE == 1 { 7 } else { 0 };
        assert_eq!(compare_self_vars(native, ours), 1);
        assert_eq!(compare_self_vars(|_| None, |_| 5), 0);
    }

    #[test]
    fn common_selves_compare_numbers_and_strings_per_listed_event() {
        let mut native = CommonSelves::default();
        native.get_mut(3).set_int(0, 5);
        native.get_mut(3).set_string(6, "kept");
        let mut ours = CommonSelves::default();
        assert_eq!(compare_common_selves(&ours, &native), 2);
        ours.get_mut(3).set_int(0, 5);
        assert_eq!(compare_common_selves(&ours, &native), 1);
        ours.get_mut(3).set_string(6, "kept");
        assert_eq!(compare_common_selves(&ours, &native), 0);
        // An event only the engine wrote is not in the save, so it is not compared.
        ours.get_mut(9).set_int(1, 1);
        assert_eq!(compare_common_selves(&ours, &native), 0);
    }

    fn native_follower(half_tile: (i32, i32), direction: i16, opacity: u8) -> NativeCharacter {
        NativeCharacter {
            id: -3,
            half_tile,
            graphic: String::new(),
            direction,
            erased: false,
            kind: 0,
            route_index: 0,
            opacity,
            move_speed: 3,
        }
    }

    #[test]
    fn followers_compare_position_facing_and_opacity() {
        let ours = [FollowerView {
            half_tile: (4, 6),
            direction: 2,
            opacity: 255,
        }];
        let same = [native_follower((4, 6), 2, 255)];
        assert_eq!(compare_followers(&ours, &same), 0);
        let moved = [native_follower((5, 6), 8, 100)];
        assert_eq!(compare_followers(&ours, &moved), 3);
        // A second follower in the save that the engine lacks.
        let two = [same[0].clone(), native_follower((0, 0), 2, 255)];
        assert_eq!(compare_followers(&ours, &two), 1);
    }

    fn tiles(size: (u32, u32, u32), ids: Vec<i32>) -> MapTiles {
        MapTiles { size, ids }
    }

    #[test]
    fn tile_diffs_name_the_layer_column_and_row() {
        // 2 wide, 3 high, 2 layers: stream order is layer, column, row.
        let native = tiles((2, 3, 2), (0..12).collect());
        let mut changed = native.clone();
        changed.ids[4] = 99; // layer 0, column 1, row 1
        changed.ids[11] = -1; // layer 1, column 1, row 2
        assert_eq!(
            diff_tiles(&changed, &native),
            vec![(0, 1, 1, 99, 4), (1, 1, 2, -1, 11)]
        );
        assert_eq!(compare_tiles(Some(&changed), &native), 2);
        assert_eq!(compare_tiles(Some(&native), &native), 0);
    }

    #[test]
    fn tile_comparison_skips_empty_saves_and_flags_size_and_missing_grids() {
        let native = tiles((2, 2, 1), vec![1, 2, 3, 4]);
        assert_eq!(compare_tiles(None, &tiles((2, 2, 1), Vec::new())), 0);
        assert_eq!(compare_tiles(None, &native), 1);
        assert_eq!(
            compare_tiles(Some(&tiles((1, 4, 1), vec![1, 2, 3, 4])), &native),
            1
        );
    }

    #[test]
    fn many_differing_tiles_are_all_counted_though_few_are_printed() {
        let native = tiles((4, 4, 1), vec![0; 16]);
        let ours = tiles((4, 4, 1), vec![1; 16]);
        assert!(16 > TILE_REPORT_CAP);
        assert_eq!(compare_tiles(Some(&ours), &native), 16);
    }
}
