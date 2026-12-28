//! A picture a parallel common event keeps on the hero follows command 124's screen X / Y
//! (character fields 6 and 7), which are the character's drawn pixel position on the screen, not
//! the tile it steps to: the picture moves with the hero's pixels a tick instead of jumping a tile
//! ahead when a step starts. The common event reads the snapshot taken after the tick's step, so
//! the picture is on the hero as the same tick leaves it, every tick, in a game that was loaded
//! from a native save.

use std::rc::Rc;

use pretty_assertions::assert_eq;
use wolf_core::{CommonEvents, InputSnapshot, MemorySaves};
use wolf_host::{EngineHost, MemoryFiles};

use crate::support::{self, command, command_with_strings, parallel_common_event};

/// The ring's picture.
const RING_PICTURE: i32 = 500;
/// The variables the common event reads the hero's screen position into.
const SCREEN_X: i32 = 2_000_001;
const SCREEN_Y: i32 = 2_000_002;
/// The common event lifts the ring this many pixels above the hero's screen Y.
const RING_LIFT_Y: i32 = 10;
/// Command 124's "other values" mode for a character, and the character: the hero.
const CHARACTER_INFO: i32 = 0x1000;
const HERO: i32 = -2;
/// The hero's screen X and Y among a character's fields.
const FIELD_SCREEN_X: i32 = 6;
const FIELD_SCREEN_Y: i32 = 7;
/// Ticks of every walk, and the ticks the hero stands before and after it.
const WALK_TICKS: u32 = 24;
const REST_TICKS: u32 = 10;
/// The hero walks at least this far, in pixels, or the walk was blocked and proved nothing.
const MIN_WALKED: f32 = 24.0;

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

/// A game whose parallel common event reads the hero's screen position and shows the ring there,
/// lifted by [`RING_LIFT_Y`].
fn game(saves: Option<Rc<MemorySaves>>) -> (EngineHost, Rc<MemorySaves>) {
    let ring = parallel_common_event(
        40,
        "ring",
        vec![
            command(124, &[SCREEN_X, CHARACTER_INFO, HERO, FIELD_SCREEN_X]),
            command(124, &[SCREEN_Y, CHARACTER_INFO, HERO, FIELD_SCREEN_Y]),
            command(121, &[SCREEN_Y, RING_LIFT_Y, 0, 0x200]),
            command_with_strings(
                150,
                &[
                    32,
                    RING_PICTURE,
                    0,
                    1,
                    1,
                    1,
                    255,
                    SCREEN_X,
                    SCREEN_Y,
                    100,
                    0,
                ],
                &["O"],
            ),
        ],
    );
    let (mut host, own_saves) =
        support::native_host_with(MemoryFiles::new(), support::NATIVE_MAGIC, |game| {
            game.common_events = CommonEvents::new(&[ring])
        });
    let saves = saves.unwrap_or(own_saves);
    host.set_save_files(saves.clone());
    (host, saves)
}

/// The game, loaded from a save a first session made after a few ticks, and settled.
fn loaded() -> EngineHost {
    let (mut first, saves) = game(None);
    support::run(&mut first, REST_TICKS);
    assert!(
        first.events.world.pictures.get(RING_PICTURE).is_some(),
        "the ring is shown"
    );
    support::save_to(&mut first, 1);
    support::assert_native_write(&first);
    let (mut host, _) = game(Some(saves));
    support::load_from(&mut host, 1);
    support::run(&mut host, REST_TICKS);
    host
}

/// The hero's screen position as the end of the tick leaves it: its drawn pixel position less the
/// camera, the middle of its tile across and the tile's bottom edge down.
fn hero_screen(host: &EngineHost) -> (i32, i32) {
    let tile = i32::try_from(host.tile_size()).expect("a tile of a few dozen pixels");
    let (px, py) = hero_world(host);
    let camera = host.events.world.variables.camera;
    #[allow(
        clippy::cast_possible_truncation,
        reason = "Game.exe truncates the pixel position toward zero"
    )]
    let screen = (
        (px - camera.0 as f32) as i32 + tile / 2,
        (py - camera.1 as f32) as i32 + tile,
    );
    screen
}

/// The hero's drawn position on the map, in pixels.
fn hero_world(host: &EngineHost) -> (f32, f32) {
    host.player.render_position(f32::from(
        u16::try_from(host.tile_size()).expect("a tile of a few dozen pixels"),
    ))
}

/// Where the ring is, undone of the common event's lift.
fn ring(host: &EngineHost) -> Option<(i32, i32)> {
    let picture = host.events.world.pictures.get(RING_PICTURE)?;
    Some((picture.look.x, picture.look.y + RING_LIFT_Y))
}

/// One walk of `heading`: per tick, the ring against the hero's screen position at the end of the
/// same tick.
fn check_walk(heading: Heading) {
    let mut host = loaded();
    let standing = hero_screen(&host);
    assert_eq!(
        ring(&host),
        Some(standing),
        "standing: the ring is on the hero"
    );

    let axis = heading.axis();
    let pick = |p: (i32, i32)| [p.0, p.1][axis];
    let start = hero_world(&host);
    let mut world = start;
    let mut previous_ring = standing;
    for tick in 0..WALK_TICKS + REST_TICKS {
        host.input = if tick < WALK_TICKS {
            heading.input()
        } else {
            InputSnapshot::default()
        };
        host.step();
        let hero = hero_screen(&host);
        let ring = ring(&host).expect("the ring stays shown");
        let moved = hero_world(&host);
        // The hero's step this tick on each axis, in whole pixels.
        #[allow(
            clippy::cast_possible_truncation,
            reason = "a step is a few whole pixels"
        )]
        let step = (
            (moved.0 - world.0).abs() as i32,
            (moved.1 - world.1).abs() as i32,
        );
        world = moved;

        // The common event read the hero where this tick's step left it.
        assert_eq!(
            ring, hero,
            "{heading:?} tick {tick}: the ring is not on the hero"
        );
        // So it never moves further than the hero does.
        for (name, before, now, step) in [
            ("x", previous_ring.0, ring.0, step.0),
            ("y", previous_ring.1, ring.1, step.1),
        ] {
            assert!(
                (now - before).abs() <= step,
                "{heading:?} tick {tick}: the ring jumped {} px on {name}, the hero stepped {step}",
                now - before
            );
        }
        previous_ring = ring;
        assert_eq!(pick(ring), pick(hero));
    }
    let walked = ([world.0, world.1][axis] - [start.0, start.1][axis]).abs();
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
