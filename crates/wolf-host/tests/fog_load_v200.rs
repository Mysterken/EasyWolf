// crates/wolf-host/tests/fog_load_v200.rs
//! a v2.x Wolf game's fog (system variables 61 to 65) and the game's own load: the title shows the
//! dust (variable 61 = 4), a `0x7D` save holds the fog variables in its system record, and the
//! load brings them back, so CONTINUE leaves the title without the dust while a save made with a
//! fog on shows that fog again. The saves are the owner's
//! (`.targets/owner_saves/v200_known_times`). Skipped without `.targets/`.

use std::path::PathBuf;
use std::rc::Rc;

use pretty_assertions::assert_eq;
use wolf_core::fog::{
    SYSTEM_FOG_BLEND, SYSTEM_FOG_NUMBER, SYSTEM_FOG_OPACITY, SYSTEM_FOG_SPEED_X, SYSTEM_FOG_SPEED_Y,
};
use wolf_core::interpreter::{ControlInput, OPCODE_SAVE_LOAD};
use wolf_core::save::NativeSave;
use wolf_core::variables::EventScope;
use wolf_core::{InputSnapshot, MemorySaves, SaveFiles};
use wolf_host::{AssetLoader, EngineHost, open_dir_files};
use wolf_parsers::EventCommand;

/// Ticks the title takes before it takes a key.
const TITLE_TICKS: u32 = 400;
/// The most ticks a load may take to reach the saved map.
const LOAD_LIMIT: u32 = 4000;
/// The title's text and menu, which the dust count leaves out.
const TITLE_UI: [(u32, u32, u32, u32); 3] =
    [(0, 0, 300, 70), (260, 370, 100, 90), (0, 455, 100, 25)];
/// A pixel this bright (its largest channel) counts as dust on the title.
const DUST_LEVEL: u8 = 100;
/// The dust of the title is some hundreds of pixels (619 against the golden's 598).
const TITLE_DUST_AT_LEAST: usize = 300;
/// Pixels of the map that the dust changes, at the least.
const DUST_CHANGES_AT_LEAST: usize = 300;
const FOG_ROW: i32 = 4;

fn press_confirm(host: &mut EngineHost, wait: u32) {
    host.input = InputSnapshot {
        action: true,
        ..InputSnapshot::default()
    };
    for _ in 0..6 {
        host.step();
    }
    host.input = InputSnapshot::default();
    for _ in 0..wait {
        host.step();
    }
}

fn command(opcode: u32, ints: &[i32]) -> EventCommand {
    EventCommand {
        command_type: opcode,
        int_args: ints.to_vec(),
        branch_depth: 0,
        str_args: Vec::new(),
        route: None,
    }
}

struct Session {
    host: EngineHost,
    saves: Rc<MemorySaves>,
    map: u32,
    /// The fog variables of the save, as its record holds them.
    saved_fog: [i32; 5],
}

fn fog_of(host: &EngineHost) -> [i32; 5] {
    [
        SYSTEM_FOG_NUMBER,
        SYSTEM_FOG_SPEED_X,
        SYSTEM_FOG_SPEED_Y,
        SYSTEM_FOG_BLEND,
        SYSTEM_FOG_OPACITY,
    ]
    .map(|n| host.events.world.variables.system_var(n))
}

/// The bright pixels of the frame outside the title's text and menu.
fn title_dust(host: &mut EngineHost) -> usize {
    host.render();
    let frame = host.presentation();
    let bytes = frame.to_rgba_bytes();
    let mut count = 0;
    for y in 0..frame.height {
        for x in 0..frame.width {
            let in_ui = TITLE_UI
                .iter()
                .any(|&(ux, uy, w, h)| (ux..ux + w).contains(&x) && (uy..uy + h).contains(&y));
            let at = 4 * (y * frame.width + x) as usize;
            if !in_ui && bytes[at..at + 3].iter().copied().max().unwrap_or(0) > DUST_LEVEL {
                count += 1;
            }
        }
    }
    count
}

/// The pixels that differ between two frames of the same size.
fn pixels_apart(a: &[u8], b: &[u8]) -> usize {
    assert_eq!(a.len(), b.len());
    (0..a.len() / 4)
        .filter(|&i| a[4 * i..4 * i + 4] != b[4 * i..4 * i + 4])
        .count()
}

fn frame(host: &mut EngineHost) -> Vec<u8> {
    host.render();
    host.presentation().to_rgba_bytes()
}

/// A game on the title, with `file` of the known saves as slot 1 and the fresh `System.sav`.
fn boot(file: &str) -> Option<(EngineHost, Rc<MemorySaves>, u32, [i32; 5])> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets");
    let (data, saves_dir) = (
        root.join("v200/Data"),
        root.join("owner_saves/v200_known_times"),
    );
    if !data.is_dir() || !saves_dir.is_dir() {
        eprintln!(
            "skipped: {} or {} not found",
            data.display(),
            saves_dir.display()
        );
        return None;
    }
    let save = std::fs::read(saves_dir.join(file)).ok()?;
    let native = NativeSave::parse(&save).ok()?;
    let map = u32::try_from(native.native_state().ok()?.map.id).ok()?;
    let (variables, _) = native.parse_variables().ok()?;
    let saved_fog = [61, 62, 63, 64, 65].map(|n| variables.system.get(&n).copied().unwrap());
    let mut host = EngineHost::new(AssetLoader::load_from(Some(open_dir_files(&data))));
    host.use_system_fonts();
    host.use_high_res_ui();
    host.use_game_step_unit();
    let saves = Rc::new(MemorySaves::new());
    saves.write("Save/SaveData01.sav", &save);
    saves.write(
        "Save/System.sav",
        &std::fs::read(saves_dir.join("System.sav")).ok()?,
    );
    host.set_save_files(saves.clone());
    for _ in 0..TITLE_TICKS {
        host.step();
    }
    Some((host, saves, map, saved_fog))
}

/// CONTINUE and the first slot, until the saved map is reached and has settled.
fn continue_game(host: &mut EngineHost, map: u32) {
    press_confirm(host, 150);
    press_confirm(host, 0);
    let mut ticks = 0;
    while host.events.map_id != map {
        assert!(ticks < LOAD_LIMIT, "the load did not reach map {map}");
        host.step();
        ticks += 1;
    }
    for _ in 0..30 {
        host.step();
    }
}

fn load(file: &str) -> Option<Session> {
    let (mut host, saves, map, saved_fog) = boot(file)?;
    continue_game(&mut host, map);
    Some(Session {
        host,
        saves,
        map,
        saved_fog,
    })
}

#[test]
fn the_title_shows_the_dust_and_continue_leaves_without_it() {
    for file in ["SaveData01.sav", "SaveData05.sav", "AutoSave.sav"] {
        let Some((mut host, _saves, map, saved_fog)) = boot(file) else {
            return;
        };
        // The title: variable 61 is the dust's row and the dust is on the screen.
        assert_eq!(host.events.world.variables.system_var(SYSTEM_FOG_NUMBER), 4);
        assert!(host.fog.is_drawn(), "{file}: no dust on the title");
        let dust = title_dust(&mut host);
        assert!(dust >= TITLE_DUST_AT_LEAST, "{file}: {dust} dust pixels");

        continue_game(&mut host, map);
        // The save holds no fog; the load brings that back, and the layer draws nothing.
        assert_eq!(saved_fog[0], -1, "{file}");
        assert_eq!(
            fog_of(&host),
            saved_fog,
            "{file}: the fog variables after the load"
        );
        assert!(!host.fog.is_drawn(), "{file}: the dust is still drawn");
    }
}

#[test]
fn a_save_made_with_the_dust_on_shows_it_again_after_its_load() {
    let Some(mut session) = load("SaveData01.sav") else {
        return;
    };
    let host = &mut session.host;
    let scope = EventScope {
        map_id: session.map,
        event_id: 0,
    };
    let settle = |host: &mut EngineHost| {
        for _ in 0..30 {
            host.step();
        }
    };
    let fire = |host: &mut EngineHost, ints: &[i32]| {
        host.events
            .interpreter
            .start(scope, &[command(OPCODE_SAVE_LOAD, ints)]);
        host.events
            .interpreter
            .resume(ControlInput::NONE, &mut host.events.world);
    };

    // No dust on the map as loaded.
    let clear = frame(host);

    // An event turns the dust on (variable 61), the game saves into slot 4.
    host.events
        .world
        .variables
        .system
        .insert(SYSTEM_FOG_NUMBER, FOG_ROW);
    settle(host);
    assert!(host.fog.is_drawn());
    let with_dust = fog_of(host);
    assert_eq!(with_dust[0], FOG_ROW);
    let dusty = frame(host);
    assert!(
        pixels_apart(&clear, &dusty) >= DUST_CHANGES_AT_LEAST,
        "the dust changes the map's frame"
    );
    fire(host, &[0, 4]);
    assert!(session.saves.read("Save/SaveData04.sav").is_some());

    // The fog goes off, then slot 4 loads: the dust is back, with the speeds it was saved with.
    session
        .host
        .events
        .world
        .variables
        .system
        .insert(SYSTEM_FOG_NUMBER, -1);
    settle(&mut session.host);
    assert!(!session.host.fog.is_drawn());
    fire(&mut session.host, &[1, 4]);
    settle(&mut session.host);
    assert_eq!(fog_of(&session.host), with_dust);
    assert!(session.host.fog.is_drawn(), "the dust is not drawn again");
    let again = frame(&mut session.host);
    assert!(pixels_apart(&clear, &again) >= DUST_CHANGES_AT_LEAST);

    // The known slot, loaded over it, takes the dust off again.
    fire(&mut session.host, &[1, 1]);
    settle(&mut session.host);
    assert_eq!(fog_of(&session.host), session.saved_fog);
    assert!(!session.host.fog.is_drawn());
}
