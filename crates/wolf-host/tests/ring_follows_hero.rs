// crates/wolf-host/tests/ring_follows_hero.rs
//! a v2.x Wolf game's flashlight ring (Common Event 40, picture 500) follows the hero by command 124's
//! screen X / Y (character fields 6 and 7), which are the character's drawn pixel position on the
//! screen, not the tile it steps to: the ring moves with the hero's 4 pixels a tick instead of
//! jumping a tile ahead when a step starts. The common event reads the snapshot taken after the
//! tick's step, so the ring is on the hero as the same tick leaves it, every tick. The save is the
//! owner's (`.targets/owner_saves/v200_known_times`). Skipped without `.targets/`.

use std::path::PathBuf;

use pretty_assertions::assert_eq;
use wolf_core::contact::HalfPoint;
use wolf_core::save::NativeSave;
use wolf_core::variables::EventScope;
use wolf_core::{InputSnapshot, MemorySaves, SaveFiles};
use wolf_host::{AssetLoader, EngineHost, open_dir_files};

/// Ticks the title takes before it takes a key.
const TITLE_TICKS: u32 = 400;
/// The most ticks a load may take to reach the saved map.
const LOAD_LIMIT: u32 = 4000;
/// The lamp switch of Common Event 40: 1 is the faint light, 2 the dark one.
const LAMP_VARIABLE: i32 = 2_900_018;
/// The ring's picture.
const RING_PICTURE: i32 = 500;
/// The common event adds this to the hero's screen Y before it shows the ring.
const RING_LIFT_Y: i32 = 10;
/// Ticks of every walk.
const WALK_TICKS: usize = 30;
/// Ticks of the walk right that takes the hero off the wall of a walk left (three tiles).
const LEAD_IN_TICKS: usize = 24;
/// Ticks the hero stands before and after a walk, and after it is placed.
const REST_TICKS: usize = 10;
/// Tile (10, 12) of map 45 for the walks up and down: the middle of the 3-wide corridor of
/// columns 9 to 11, open on rows 9 to 14 in all three columns and on to row 7 above and row 17
/// below in column 10, so a 30-tick walk (3.75 tiles) either way stays on open floor. (The saved
/// tile, (8, 7), has a wall above it and does not let the hero down.)
const OPEN_FLOOR: (i32, i32) = (10, 12);
/// The hero walks at least this far, in pixels, or the walk was blocked and proved nothing.
const MIN_WALKED: f32 = 64.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Heading {
    Right,
    Left,
    Up,
    Down,
}

impl Heading {
    fn input(self) -> InputSnapshot {
        InputSnapshot {
            right: self == Self::Right,
            left: self == Self::Left,
            up: self == Self::Up,
            down: self == Self::Down,
            ..InputSnapshot::default()
        }
    }

    /// The axis the walk goes along: 0 for X, 1 for Y.
    fn axis(self) -> usize {
        usize::from(matches!(self, Self::Up | Self::Down))
    }
}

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

/// The game with the owner's first slot loaded and settled on its map.
fn load() -> Option<(EngineHost, u32)> {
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
    let save = std::fs::read(saves_dir.join("SaveData01.sav")).ok()?;
    let native = NativeSave::parse(&save).ok()?;
    let map = u32::try_from(native.native_state().ok()?.map.id).ok()?;
    let mut host = EngineHost::new(AssetLoader::load_from(Some(open_dir_files(&data))));
    host.use_system_fonts();
    host.use_high_res_ui();
    host.use_game_step_unit();
    let saves = std::rc::Rc::new(MemorySaves::new());
    saves.write("Save/SaveData01.sav", &save);
    saves.write(
        "Save/System.sav",
        &std::fs::read(saves_dir.join("System.sav")).ok()?,
    );
    host.set_save_files(saves);
    for _ in 0..TITLE_TICKS {
        host.step();
    }
    press_confirm(&mut host, 150);
    press_confirm(&mut host, 0);
    let mut ticks = 0;
    while host.events.map_id != map {
        assert!(ticks < LOAD_LIMIT, "the load did not reach map {map}");
        host.step();
        ticks += 1;
    }
    for _ in 0..30 {
        host.step();
    }
    Some((host, map))
}

/// The hero's screen position as the end of the tick leaves it: its drawn pixel position less the
/// camera, the middle of its tile across and the tile's bottom edge down (Game.exe's pixel
/// truncation toward zero).
fn hero_screen(host: &EngineHost) -> (i32, i32) {
    let tile = i32::try_from(host.tile_size).unwrap();
    let (px, py) = hero_world(host);
    let camera = host.events.world.variables.camera;
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
    let screen = (
        (px - camera.0 as f32) as i32 + tile / 2,
        (py - camera.1 as f32) as i32 + tile,
    );
    screen
}

/// The hero's drawn position on the map, in pixels.
fn hero_world(host: &EngineHost) -> (f32, f32) {
    host.player.render_position(f32::from(
        u16::try_from(host.tile_size).expect("a tile of a few dozen pixels"),
    ))
}

/// Where the ring is, undone of the common event's lift.
fn ring(host: &EngineHost) -> Option<(i32, i32)> {
    let picture = host.events.world.pictures.get(RING_PICTURE)?;
    Some((picture.look.x, picture.look.y - RING_LIFT_Y))
}

/// One walk of `heading`: per tick, the ring against the hero's screen position at the end of the
/// same tick.
fn check_walk(heading: Heading) {
    let Some((mut host, map)) = load() else {
        return;
    };
    let scope = EventScope {
        map_id: map,
        event_id: 0,
    };
    assert!(host.events.world.variables.set_int(scope, LAMP_VARIABLE, 2));

    match heading {
        // A wall is left of the saved position: walk off it first.
        Heading::Left => {
            host.input = Heading::Right.input();
            for _ in 0..LEAD_IN_TICKS {
                host.step();
            }
            host.input = InputSnapshot::default();
        }
        // The saved tile does not let the hero up or down: stand it on open floor.
        Heading::Up | Heading::Down => {
            let (x, y) = OPEN_FLOOR;
            host.player.warp_to(HalfPoint::of_tile(x, y));
        }
        Heading::Right => {}
    }
    for _ in 0..REST_TICKS {
        host.step();
    }

    // Standing, the ring is on the hero across. Down it sits a constant `bias` from the hero's
    // Y that the picture show adds (measured at rest, 20 px above on map 45): it comes from the
    // common event, not from the screen position, so it is taken off.
    let standing = hero_screen(&host);
    let rest = ring(&host).expect("the lamp shows its ring");
    assert_eq!(rest.0, standing.0, "standing: the ring is on the hero");
    let bias = (0, rest.1 - standing.1);
    assert_eq!(bias, (0, -20), "the picture show's own offset");
    let mut previous_ring = standing;

    let axis = heading.axis();
    let pick = |p: (i32, i32)| [p.0, p.1][axis];
    let start = hero_world(&host);
    let mut world = start;
    let mut trace = Vec::new();
    let mut walked_on = 0;
    for tick in 0..WALK_TICKS + REST_TICKS {
        host.input = if tick < WALK_TICKS {
            heading.input()
        } else {
            InputSnapshot::default()
        };
        host.step();
        let hero = hero_screen(&host);
        let ring = ring(&host)
            .map(|r| (r.0 - bias.0, r.1 - bias.1))
            .expect("the ring stays shown");
        let moved = hero_world(&host);
        // The hero's step this tick on each axis, in whole pixels.
        #[allow(clippy::cast_possible_truncation)]
        let step = (
            (moved.0 - world.0).abs() as i32,
            (moved.1 - world.1).abs() as i32,
        );
        world = moved;
        walked_on += i32::from(pick(step) != 0);
        trace.push((tick, pick(ring) - pick(hero), pick(step), pick(hero)));

        // The common event read the hero where this tick's step left it.
        assert_eq!(
            ring, hero,
            "{heading:?} tick {tick}: the ring is not on the hero"
        );
        // So it never moves further than the hero does.
        for (axis, before, now, step) in [
            ("x", previous_ring.0, ring.0, step.0),
            ("y", previous_ring.1, ring.1, step.1),
        ] {
            assert!(
                (now - before).abs() <= step,
                "{heading:?} tick {tick}: the ring jumped {} px on {axis}, the hero stepped {step}",
                now - before
            );
        }
        previous_ring = ring;
    }
    let walked = ([world.0, world.1][axis] - [start.0, start.1][axis]).abs();
    eprintln!(
        "{heading:?}: (tick, ring minus hero, hero step, hero screen) {trace:?}; walked {walked} px on {walked_on} ticks"
    );
    assert!(
        walked >= MIN_WALKED,
        "{heading:?}: the hero walked {walked} px (blocked?)"
    );
}

#[test]
fn the_ring_is_on_the_hero_walking_right() {
    check_walk(Heading::Right);
}

#[test]
fn the_ring_is_on_the_hero_walking_left() {
    check_walk(Heading::Left);
}

#[test]
fn the_ring_is_on_the_hero_walking_up() {
    check_walk(Heading::Up);
}

#[test]
fn the_ring_is_on_the_hero_walking_down() {
    check_walk(Heading::Down);
}
