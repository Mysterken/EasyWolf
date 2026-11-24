//! Compares the opcode torture map's results in `EasyWolf` against a save written by Windows
//! `Game.exe` after the same run (`tools/build_opcode_torture_map.py`).
//!
//! ```text
//! cargo run --release -p wolf-host --example compare_torture_save -- \
//!     --data-dir <DIR> --save <SaveData01.sav> [--ticks N|auto] [--mouse X,Y] [--full-state]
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
//! Exits `0` when all match and `1` when any differ or an argument or file is bad.

use std::path::PathBuf;
use std::process::ExitCode;

use wolf_core::save::{NativePicture, NativeSave, NativeState, NativeTail, StateError};
use wolf_core::screen::ScreenTone;
use wolf_core::variables::EventScope;
use wolf_host::{AssetLoader, EngineHost, open_dir_files};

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
    let (mut data_dir, mut save, mut ticks, mut mouse, mut full_state) =
        (None, None, Ticks::Fixed(DEFAULT_TICKS), None, false);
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
            other => return Err(format!("unknown argument {other}")),
        }
    }
    Ok(Args {
        data_dir: data_dir.ok_or("--data-dir <DIR> is required")?,
        save: save.ok_or("--save <SaveData01.sav> is required")?,
        ticks,
        mouse,
        full_state,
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
    differing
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
