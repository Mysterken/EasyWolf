//! Synthetic (Tier 1) savestate tests: a runner in the middle of everything round-trips, and
//! broken bytes are errors, never panics.

use std::sync::Arc;

use pretty_assertions::assert_eq;
use wolf_parsers::map::WolfMapEvent;

use super::*;
use crate::common_event::CommonEvents;
use crate::interpreter::{ControlInput, EventInterpreter};
use crate::parallel::ParallelPage;
use crate::picture::{PictureAction, PictureChange, PictureCommand, PictureSource};
use crate::picture_effect::{PictureEffect, PictureFilter};
use crate::random::SeededRandom;
use crate::save::SavedBgs;
use crate::test_support::{
    command, message, test_common_event, test_event, triggered_common_event,
};
use crate::variables::EventScope;

const MAP: u32 = 4;
/// `V[n]` as a command operand.
const fn v(n: i32) -> i32 {
    2_000_000 + n
}
/// A random value `0..=n` as a command operand.
const fn random(n: i32) -> i32 {
    8_000_000 + n
}

/// `V[dest] += random(0..=n)`.
fn roll_into(dest: i32, n: i32) -> wolf_parsers::EventCommand {
    command(121, &[v(dest), random(n), 0, 0x100])
}

fn wait(frames: i32) -> wolf_parsers::EventCommand {
    command(180, &[frames])
}

/// Common event 1 calls 2, which waits; 3 runs in parallel while `V[9] == 0`.
fn common_events() -> CommonEvents {
    CommonEvents::new(&[
        test_common_event(
            1,
            "Outer",
            0,
            0,
            None,
            vec![command(210, &[500_002, 0]), wait(1)],
        ),
        test_common_event(2, "Inner", 0, 0, None, vec![roll_into(3, 9), wait(30)]),
        triggered_common_event(3, 0x22, v(9), 0, vec![roll_into(2, 50), wait(5)]),
    ])
}

/// Event 7 shows a message from a parallel page.
fn events() -> Vec<WolfMapEvent> {
    vec![test_event(
        7,
        2,
        3,
        2,
        vec![roll_into(1, 100), message("Hello"), wait(2)],
    )]
}

/// Resolves the frames of [`common_events`] and [`events`].
fn resolver(source: FrameSource) -> Option<Arc<crate::command_list::CommandList>> {
    match source {
        FrameSource::CommonEvent(id) => common_events().get(id).map(|e| Arc::clone(&e.commands)),
        FrameSource::MapEvent {
            map_id: MAP,
            event_id,
            page_index,
        } => {
            let events = events();
            let event = events.iter().find(|event| event.id == event_id)?;
            let page = event.pages.get(page_index)?;
            Some(Arc::new(page.commands.as_slice().into()))
        }
        _ => None,
    }
}

/// A runner on map [`MAP`] with every part of the state away from its default.
fn busy_runner() -> (EventRunner, Player) {
    let mut runner = EventRunner::new();
    runner.map_id = MAP;
    runner.world.common_events = common_events();
    let events = events();
    runner.reset_actors(&events);
    let world = &mut runner.world;
    world.set_random(SeededRandom::at_state(123_456));
    let vars = &mut world.variables;
    vars.globals.insert(1, 42);
    vars.strings.insert(2, "two".to_owned());
    vars.system.insert(20, 7);
    vars.system_strings.insert(3, "sys".to_owned());
    vars.self_vars
        .insert((MAP, 7), [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
    world.common_selves.get_mut(1).set_int(4, 99);
    world.common_selves.get_mut(1).set_string(5, "cself");
    world.pictures.apply(PictureCommand {
        ids: (1, 1),
        delay: 0,
        action: PictureAction::Show {
            source: PictureSource::File("Picture/a.png".to_owned()),
            change: PictureChange::default(),
        },
    });
    world.pictures.apply(PictureCommand {
        ids: (1, 1),
        delay: 0,
        action: PictureAction::Move(PictureChange {
            x: Some(100),
            y: Some(40),
            duration: 60,
            ..PictureChange::default()
        }),
    });
    // Command 290 type 52: a picture on a map event and one on the hero.
    let attach = |picture, layer, no_map_zoom| crate::picture::PictureAttach {
        picture,
        op: crate::picture::AttachOp::from_layer(layer),
        no_map_zoom,
    };
    let attachments = world.pictures.attachments_mut();
    attachments.apply(crate::actor::RouteTarget::Event(7), attach(1, 2, true));
    attachments.apply(crate::actor::RouteTarget::Hero, attach(9, -1, false));
    world.screen_tone.change([50, 60, 70], 20);
    world.map_zoom.change(10, 10, 150, 30);
    world.screen_shake.start(true, 4, 4, 30);
    world.playing_bgm = Some(3);
    world.playing_bgs.insert(
        1,
        SavedBgs {
            file: "BGM/rain.ogg".to_owned(),
            volume: 80,
            pitch: 100,
            pan: 0,
            number: Some(2),
        },
    );
    world.variables.shadows.hero = 3;
    world.variables.shadows.followers[1] = -2;
    // As the runner's tick leaves them: a restore draws the restored shadows at once.
    world.variables.latch_shadows();
    world.pictures.apply(PictureCommand {
        ids: (1, 1),
        delay: 0,
        action: PictureAction::Effect(PictureEffect::Filter(PictureFilter::Invert)),
    });
    let scope = EventScope {
        map_id: MAP,
        event_id: crate::parallel::NO_MAP_EVENT,
    };
    let outer = runner.world.common_events.get(1).cloned().unwrap();
    runner.interpreter.start_common(scope, &outer);
    let input = ControlInput::default();
    runner.interpreter.resume(&input, &mut runner.world);
    runner.parallel.refresh(&runner.world, MAP);
    runner.parallel.tick(&input, &mut runner.world, MAP);
    let page = ParallelPage {
        event_id: 7,
        page: 0,
        commands: &events[0].pages[0].commands,
    };
    runner
        .parallel_events
        .run_page(&page, &input, &mut runner.world, MAP);
    let mut player = Player::new(5, 6);
    player.facing = crate::direction::Direction::Left;
    player.move_speed = 4;
    runner.hero.opacity = 128;
    (runner, player)
}

fn meta() -> StateMeta {
    StateMeta {
        game_title: "Synthetic".to_owned(),
        adjusted_version: 3_691,
        footer_byte: 0x66,
        tick_count: 1_234,
        autotile_frame: 41,
        play_time_ms: 98_765,
        map_id: MAP,
        hero_tile: (5, 6),
    }
}

fn state_of(runner: &EventRunner, player: &Player) -> Vec<u8> {
    let mut builder = StateBuilder::new(&meta());
    builder.core(runner, player);
    builder.section(tags::HOST_FIRST, |w| w.u32(7));
    builder.finish()
}

#[test]
fn a_left_window_round_trips_and_can_still_be_answered() {
    let events = events();
    let page = ParallelPage {
        event_id: 7,
        page: 0,
        commands: &events[0].pages[0].commands,
    };
    let restore = |bytes: &[u8]| {
        let mut restored = EventRunner::new();
        restored.world.common_events = common_events();
        StateFile::parse(bytes)
            .unwrap()
            .restore_core(
                &mut restored,
                &mut Player::new(0, 0),
                &self::events(),
                &mut resolver,
            )
            .unwrap();
        restored
    };
    for from_common in [false, true] {
        let (mut runner, player) = busy_runner();
        let input = ControlInput::default();
        runner
            .parallel_events
            .run_page(&page, &input, &mut runner.world, MAP);
        // A map change stops the run; its message stays.
        runner.parallel_events.clear();
        if from_common {
            runner.parallel.left = runner.parallel_events.left.take();
        }
        assert_eq!(runner.message(), Some("Hello"));
        let bytes = state_of(&runner, &player);
        let file = StateFile::parse(&bytes).unwrap();
        assert!(file.section(tags::LEFT_WINDOW).is_some());
        let mut restored = restore(&bytes);
        assert_eq!(restored.message(), Some("Hello"));

        let mut confirm = ControlInput::default();
        confirm.pressed.action = true;
        // The message types out, then a press closes it.
        for press in (0..100).map(|frame| frame % 2 == 0) {
            let keys = if press { &confirm } else { &input };
            restored
                .parallel_events
                .answer_prompt(keys, &mut restored.world);
            restored.parallel.answer_prompt(keys, &mut restored.world);
        }
        assert_eq!(restored.message(), None);
        // Answered, it is saved no more.
        let bytes = state_of(&restored, &player);
        let file = StateFile::parse(&bytes).unwrap();
        assert!(file.section(tags::LEFT_WINDOW).is_none());
        assert_eq!(restore(&bytes).message(), None);
    }
}

#[test]
fn a_waiting_close_request_round_trips_and_an_older_state_has_none() {
    let (mut runner, player) = busy_runner();
    // The main event runs the map page that shows a message.
    let start = |runner: &mut EventRunner| {
        let scope = EventScope {
            map_id: MAP,
            event_id: 7,
        };
        let commands = Arc::new(events()[0].pages[0].commands.as_slice().into());
        runner.interpreter = EventInterpreter::new();
        runner.interpreter.start_map_page(scope, commands, 0);
        runner
            .interpreter
            .resume(&ControlInput::default(), &mut runner.world);
    };
    start(&mut runner);
    assert!(runner.interpreter.force_close_message(), "a message shows");
    let bytes = state_of(&runner, &player);
    let file = StateFile::parse(&bytes).unwrap();
    assert!(file.section(tags::MESSAGE_CLOSE).is_some());
    let restore = |bytes: &[u8]| {
        let mut restored = EventRunner::new();
        restored.world.common_events = common_events();
        StateFile::parse(bytes)
            .unwrap()
            .restore_core(
                &mut restored,
                &mut Player::new(0, 0),
                &events(),
                &mut resolver,
            )
            .unwrap();
        restored
    };
    assert!(restore(&bytes).interpreter.close_requested());

    let (mut runner, player) = busy_runner();
    start(&mut runner);
    let without = state_of(&runner, &player);
    let file = StateFile::parse(&without).unwrap();
    assert!(file.section(tags::MESSAGE_CLOSE).is_none());
    assert!(!restore(&without).interpreter.close_requested());
}

#[test]
fn a_busy_runner_round_trips() {
    let (runner, player) = busy_runner();
    // The state the test means to cover is there before the round trip.
    assert!(runner.interpreter.is_running(), "the main event waits");
    assert_eq!(
        runner.parallel_events.running_ids(),
        vec![7],
        "the parallel page runs"
    );
    assert!(runner.shown_message().is_some(), "a message is open");
    let bytes = state_of(&runner, &player);

    let file = StateFile::parse(&bytes).unwrap();
    assert_eq!(file.meta, meta());
    assert_eq!(StateMeta::peek(&bytes).unwrap(), meta());
    assert_eq!(
        file.section(tags::HOST_FIRST),
        Some(&7_u32.to_le_bytes()[..])
    );

    let mut restored = EventRunner::new();
    restored.world.common_events = common_events();
    let mut restored_player = Player::new(0, 0);
    file.restore_core(
        &mut restored,
        &mut restored_player,
        &events(),
        &mut resolver,
    )
    .unwrap();
    assert_eq!(restored, runner);
    assert_eq!(restored_player, player);
    let shadows = restored.world.variables.shadows;
    assert_eq!((shadows.hero, shadows.followers[1]), (3, -2));
    assert_eq!(
        restored.world.pictures.get(1).unwrap().filters,
        [PictureFilter::Invert]
    );
    // The attached pictures survive the round trip, the map event's included.
    let attached: Vec<i32> = restored
        .world
        .pictures
        .attachments()
        .iter()
        .map(|(id, _)| id)
        .collect();
    assert_eq!(attached, [1, 9]);
    assert_eq!(
        restored.world.random().state(),
        runner.world.random().state()
    );
    // The same state writes the same bytes.
    assert_eq!(state_of(&restored, &restored_player), bytes);
}

#[test]
fn character_overlay_layers_round_trip_and_an_older_state_has_none() {
    let (mut runner, player) = busy_runner();
    runner.hero.set_overlay_layer(-2, "CharaChip/Back.png");
    runner.hero.set_overlay_layer(3, "CharaChip/Front.png");
    runner
        .follower_actor_mut(0)
        .unwrap()
        .set_overlay_layer(1, "CharaChip/Scarf.png");
    runner.actors[0].set_overlay_layer(1, "CharaChip/Hat.png");
    let bytes = state_of(&runner, &player);
    let restore = |bytes: &[u8]| {
        let mut restored = EventRunner::new();
        restored.world.common_events = common_events();
        StateFile::parse(bytes)
            .unwrap()
            .restore_core(
                &mut restored,
                &mut Player::new(0, 0),
                &events(),
                &mut resolver,
            )
            .unwrap();
        restored
    };
    let restored = restore(&bytes);
    assert_eq!(restored.hero.overlay_layers(), runner.hero.overlay_layers());
    assert_eq!(
        restored.follower_actor(0).unwrap().overlay_layers(),
        runner.follower_actor(0).unwrap().overlay_layers()
    );
    assert_eq!(
        restored.actors[0].overlay_layers(),
        runner.actors[0].overlay_layers()
    );
    assert_eq!(restored.hero.overlay_layers().len(), 2);

    // A state written before overlay layers were modelled has no section: no layers.
    let mut builder = StateBuilder::new(&meta());
    builder.core(&runner, &player);
    let core = builder.finish();
    let file = StateFile::parse(&core).unwrap();
    let section = file.section(tags::OVERLAYS).unwrap();
    let older = &core[..core.len() - 6 - section.len()];
    let restored = restore(older);
    assert!(restored.hero.overlay_layers().is_empty());
    assert!(restored.actors[0].overlay_layers().is_empty());
}

#[test]
fn a_restored_runner_goes_on_as_the_original() {
    let (mut runner, player) = busy_runner();
    let bytes = state_of(&runner, &player);
    let mut restored = EventRunner::new();
    restored.world.common_events = common_events();
    let mut restored_player = Player::new(0, 0);
    StateFile::parse(&bytes)
        .unwrap()
        .restore_core(
            &mut restored,
            &mut restored_player,
            &events(),
            &mut resolver,
        )
        .unwrap();
    let input = ControlInput::default();
    for _ in 0..40 {
        for run in [&mut runner, &mut restored] {
            run.interpreter.resume(&input, &mut run.world);
            run.parallel.refresh(&run.world, MAP);
            run.parallel.tick(&input, &mut run.world, MAP);
        }
    }
    assert_eq!(restored, runner);
    assert_eq!(
        restored.world.random().state(),
        runner.world.random().state()
    );
}

#[test]
fn a_frame_whose_commands_are_gone_is_an_error_and_changes_nothing() {
    let (runner, player) = busy_runner();
    let bytes = state_of(&runner, &player);
    let mut target = EventRunner::new();
    let before = target.clone();
    let mut player_target = Player::new(0, 0);
    let mut nothing = |_: FrameSource| None;
    let error = StateFile::parse(&bytes)
        .unwrap()
        .restore_core(&mut target, &mut player_target, &events(), &mut nothing)
        .unwrap_err();
    assert!(matches!(error, StateError::MissingFrame(_)), "{error:?}");
    assert_eq!(target, before, "a failed restore leaves the runner alone");
}

#[test]
fn bad_magic_versions_and_cut_states_are_errors() {
    let (runner, player) = busy_runner();
    let bytes = state_of(&runner, &player);
    assert_eq!(
        StateFile::parse(b"NOTSTATE").unwrap_err(),
        StateError::InvalidMagic
    );
    assert_eq!(
        StateMeta::peek(b"EWS").unwrap_err(),
        StateError::InvalidMagic
    );
    let mut future = bytes.clone();
    future[8..10].copy_from_slice(&9_u16.to_le_bytes());
    assert_eq!(
        StateMeta::peek(&future).unwrap_err(),
        StateError::UnsupportedVersion(9)
    );
    // Every cut of a core-only state is an error, never a panic (a cut just before a host
    // section would leave a whole core state, which reads).
    let mut builder = StateBuilder::new(&meta());
    builder.core(&runner, &player);
    let core = builder.finish();
    // The masks, shadows, picture filter, motion and overlay sections are optional and last: a
    // cut just before one of them is a whole older state, which reads with that state's defaults.
    let file = StateFile::parse(&core).unwrap();
    let mut end = core.len();
    let optional_cuts: Vec<usize> = [
        tags::OVERLAYS,
        tags::MOTION_HISTORY,
        tags::PICTURE_FILTERS,
        tags::SHADOWS,
        tags::MASKS,
    ]
    .into_iter()
    .map(|tag| {
        end -= 6 + file.section(tag).map_or(0, <[u8]>::len);
        end
    })
    .collect();
    for len in (0..core.len()).filter(|len| !optional_cuts.contains(len)) {
        let cut = &core[..len];
        let result = StateFile::parse(cut).and_then(|file| {
            let mut target = EventRunner::new();
            target.world.common_events = common_events();
            file.restore_core(
                &mut target,
                &mut Player::new(0, 0),
                &events(),
                &mut resolver,
            )
        });
        assert!(result.is_err(), "a state cut at {len} bytes read");
    }
}

#[test]
fn flipped_bytes_never_panic() {
    let (runner, player) = busy_runner();
    let bytes = state_of(&runner, &player);
    for at in (0..bytes.len()).step_by(7) {
        let mut broken = bytes.clone();
        broken[at] ^= 0xA5;
        if let Ok(file) = StateFile::parse(&broken) {
            let mut target = EventRunner::new();
            target.world.common_events = common_events();
            let _ = file.restore_core(
                &mut target,
                &mut Player::new(0, 0),
                &events(),
                &mut resolver,
            );
        }
    }
}

#[test]
fn a_missing_core_section_is_an_error() {
    let bytes = StateBuilder::new(&meta()).finish();
    let file = StateFile::parse(&bytes).unwrap();
    let error = file
        .restore_core(
            &mut EventRunner::new(),
            &mut Player::new(0, 0),
            &[],
            &mut resolver,
        )
        .unwrap_err();
    assert_eq!(error, StateError::Corrupt("a core section is missing"));
}

#[test]
fn the_random_state_is_restored_verbatim() {
    let runner = EventRunner::new();
    runner.world.set_random(SeededRandom::at_state(0x7000_0001));
    runner.world.random().roll();
    let state = runner.world.random().state();
    let bytes = state_of(&runner, &Player::new(0, 0));
    let mut restored = EventRunner::new();
    StateFile::parse(&bytes)
        .unwrap()
        .restore_core(&mut restored, &mut Player::new(0, 0), &[], &mut resolver)
        .unwrap();
    assert_eq!(restored.world.random().state(), state);
    // The next rolls are the same.
    assert_eq!(restored.world.random().roll(), runner.world.random().roll());
}

#[test]
fn loading_a_state_keeps_the_rng_tape_and_its_place() {
    use crate::random::RandomSource as _;
    let runner = EventRunner::new();
    runner.world.set_random(SeededRandom::at_state(0x7000_0001));
    let state = runner.world.random().state();
    let bytes = state_of(&runner, &Player::new(0, 0));
    let mut restored = EventRunner::new();
    restored
        .world
        .set_random_tape(crate::random::TapeRandom::new(vec![11, 22], 99));
    assert_eq!(restored.world.random().next_u32(), 11);
    StateFile::parse(&bytes)
        .unwrap()
        .restore_core(&mut restored, &mut Player::new(0, 0), &[], &mut resolver)
        .unwrap();
    assert_eq!(restored.world.random().tape_stats(), Some((1, 2, 0)));
    assert_eq!(restored.world.random().state(), state);
    assert_eq!(restored.world.random().next_u32(), 22);
    // Past the tape, the fallback generator runs from the saved state.
    assert_eq!(
        restored.world.random().next_u32(),
        SeededRandom::at_state(state).next_u32()
    );
}

#[test]
fn a_state_holding_the_hero_shadow_in_system_variable_36_alone_shows_it() {
    use crate::system_info::SYSTEM_HERO_SHADOW;
    // (the shadow section, system variable 36) -> the shadow restored. A shadow the
    // state shows wins; a variable whose low byte is 0 changes nothing.
    for (shadow, variable, restored_shadow) in [(0, 6, 6), (3, 6, 3), (0, 0x100, 0)] {
        let (mut runner, player) = busy_runner();
        runner.world.variables.shadows.hero = shadow;
        runner.hero.shadow = shadow;
        runner
            .world
            .variables
            .system
            .insert(SYSTEM_HERO_SHADOW, variable);
        let bytes = state_of(&runner, &player);
        let mut restored = EventRunner::new();
        restored.world.common_events = common_events();
        StateFile::parse(&bytes)
            .unwrap()
            .restore_core(
                &mut restored,
                &mut Player::new(0, 0),
                &events(),
                &mut resolver,
            )
            .unwrap();
        assert_eq!(
            (restored.world.variables.shadows.hero, restored.hero.shadow),
            (restored_shadow, restored_shadow),
            "section {shadow}, variable {variable}"
        );
    }
}

/// `value` written alone, then read back from the same bytes with nothing left over.
fn round_trip<T: Persist + PartialEq + std::fmt::Debug>(value: &T) {
    let mut w = Writer::new();
    w.save(value);
    let bytes = w.into_bytes();
    let mut r = Reader::new(&bytes);
    assert_eq!(&r.load::<T>().unwrap(), value);
    r.finish().unwrap();
}

#[test]
fn the_generic_containers_round_trip() {
    round_trip(&1.5_f32);
    round_trip(&f32::NEG_INFINITY);
    round_trip(&std::collections::VecDeque::from([3_u32, 1, 2]));
    round_trip(&[7_u8, 8, 9]);
    round_trip(&Box::new(42_i32));
    round_trip(&std::rc::Rc::new(5_u16));
    round_trip(&(1_u8, -2_i32, true));
}

#[test]
fn a_wrong_array_length_and_trailing_bytes_are_corrupt() {
    let mut w = Writer::new();
    w.save(&vec![1_u8, 2]);
    let bytes = w.into_bytes();
    assert_eq!(
        Reader::new(&bytes).load::<[u8; 3]>(),
        Err(StateError::Corrupt("array length"))
    );
    let mut r = Reader::new(&bytes);
    r.load::<u32>().unwrap();
    assert_eq!(
        r.finish(),
        Err(StateError::Corrupt("trailing bytes in a section"))
    );
    assert_eq!(
        format!("{:?}", Reader::new(&bytes)),
        "Reader { remaining: 6, resolver: false }"
    );
}

#[test]
fn a_diagonal_slide_round_trips_and_an_older_state_has_none() {
    let (mut runner, player) = busy_runner();
    let without = state_of(&runner, &player);
    let file = StateFile::parse(&without).unwrap();
    assert!(file.section(tags::DIAGONAL_SLIDES).is_none());
    runner.actors[0].diagonal_slide = true;
    runner.follower_actor_mut(1).unwrap().diagonal_slide = true;
    let bytes = state_of(&runner, &player);
    let restore = |bytes: &[u8]| {
        let mut restored = EventRunner::new();
        restored.world.common_events = common_events();
        StateFile::parse(bytes)
            .unwrap()
            .restore_core(
                &mut restored,
                &mut Player::new(0, 0),
                &events(),
                &mut resolver,
            )
            .unwrap();
        let actors: Vec<bool> = restored.actors.iter().map(|a| a.diagonal_slide).collect();
        let followers = [0, 1].map(|k| restored.follower_actor(k).unwrap().diagonal_slide);
        (actors, followers, restored.hero.diagonal_slide)
    };
    let (actors, followers, hero) = restore(&bytes);
    assert!(actors[0] && !actors[1..].contains(&true) && hero);
    assert_eq!(followers, [false, true]);
    let (actors, followers, hero) = restore(&without);
    assert!(!actors.contains(&true) && !followers.contains(&true) && hero);
}
