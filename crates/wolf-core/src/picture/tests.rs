//! Unit tests of the `picture` module.

use super::*;
use crate::compat::PictureBox;
use crate::text_codes::{Align, TextLine};
use pretty_assertions::assert_eq;

fn file(name: &str) -> PictureSource {
    PictureSource::File(name.to_owned())
}

fn show(id: i32, x: i32, y: i32) -> PictureCommand {
    PictureCommand {
        ids: (id, id),
        delay: 0,
        action: PictureAction::Show {
            source: file("Picture/A.png"),
            change: PictureChange {
                x: Some(x),
                y: Some(y),
                ..PictureChange::default()
            },
        },
    }
}

fn show_file(id: i32, name: &str) -> PictureCommand {
    PictureCommand {
        ids: (id, id),
        delay: 0,
        action: PictureAction::Show {
            source: file(name),
            change: PictureChange::default(),
        },
    }
}

#[test]
fn showing_a_screenshot_again_asks_for_a_new_capture() {
    let mut pictures = Pictures::default();
    pictures.apply(show(1, 0, 0));
    assert_eq!(pictures.take_screenshot_requests(), Vec::<String>::new());
    pictures.apply(show_file(1, "<SCREENSHOT>"));
    pictures.apply(show_file(2, "<MAP_SCREENSHOT>"));
    assert_eq!(
        pictures.take_screenshot_requests(),
        ["<SCREENSHOT>", "<MAP_SCREENSHOT>"]
    );
    assert_eq!(pictures.take_screenshot_requests(), Vec::<String>::new());
    // The same picture, already showing it, asks again; the pair counts once.
    pictures.apply(show_file(1, "<SCREENSHOT>"));
    pictures.apply(show_file(3, "<SCREENSHOT>"));
    assert_eq!(pictures.take_screenshot_requests(), ["<SCREENSHOT>"]);
}

fn moved(id: i32, change: PictureChange) -> PictureCommand {
    PictureCommand {
        ids: (id, id),
        delay: 0,
        action: PictureAction::Move(change),
    }
}

fn erase(ids: (i32, i32), duration: u32) -> PictureCommand {
    PictureCommand {
        ids,
        delay: 0,
        action: PictureAction::Erase { duration },
    }
}

fn look(pictures: &Pictures, id: i32) -> PictureLook {
    pictures.get(id).unwrap().look
}

fn linked(x: i32, y: i32) -> PictureChange {
    PictureChange {
        x: Some(x),
        y: Some(y),
        link_to_scroll: true,
        ..PictureChange::default()
    }
}

fn show_with(id: i32, change: PictureChange) -> PictureCommand {
    PictureCommand {
        ids: (id, id),
        delay: 0,
        action: PictureAction::Show {
            source: file("Picture/A.png"),
            change,
        },
    }
}

fn at(pictures: &Pictures, id: i32) -> (i32, i32) {
    (look(pictures, id).x, look(pictures, id).y)
}

#[test]
fn a_linked_show_stores_the_given_position_plus_the_camera() {
    // The UTF-8 3.x game: screen coordinates in, map
    // coordinates stored.
    let mut pictures = Pictures::new();
    pictures.set_camera((0, 48));
    pictures.apply(show_with(1, linked(0, -16)));
    assert_eq!(at(&pictures, 1), (0, 32));
    assert!(pictures.get(1).unwrap().link_to_scroll);
    // Map 187's event 0 on a later run, the camera elsewhere: the same
    // stored position.
    pictures.set_camera((229, 2));
    pictures.apply(show_with(1, linked(-229, 30)));
    assert_eq!(at(&pictures, 1), (0, 32));
}

#[test]
fn a_show_without_the_link_stores_the_given_position() {
    let mut pictures = Pictures::new();
    pictures.set_camera((50, 60));
    pictures.apply(show(1, 10, 20));
    assert_eq!(at(&pictures, 1), (10, 20));
    assert!(!pictures.get(1).unwrap().link_to_scroll);
}

#[test]
fn an_absolute_linked_move_gives_the_position_plus_the_camera() {
    // Only a relative offset of a picture that is already
    // linked is kept as it is.
    let mut pictures = Pictures::new();
    pictures.set_camera((100, 10));
    pictures.apply(show_with(1, linked(0, 0)));
    pictures.set_camera((300, 40));
    pictures.apply(moved(1, linked(150, 25)));
    assert_eq!(at(&pictures, 1), (450, 65));
    assert!(pictures.get(1).unwrap().link_to_scroll);
}

#[test]
fn a_relative_linked_move_of_a_linked_picture_keeps_its_offset() {
    let mut pictures = Pictures::new();
    pictures.set_camera((100, 10));
    pictures.apply(show_with(1, linked(0, 0)));
    assert_eq!(at(&pictures, 1), (100, 10));
    pictures.set_camera((130, 15));
    pictures.apply(moved(
        1,
        PictureChange {
            relative: true,
            ..linked(5, 7)
        },
    ));
    assert_eq!(at(&pictures, 1), (105, 17));
    assert!(pictures.get(1).unwrap().link_to_scroll);
}

#[test]
fn a_relative_linked_move_of_an_unlinked_picture_adds_the_camera() {
    let mut pictures = Pictures::new();
    pictures.apply(show(1, 5, 5));
    pictures.set_camera((100, 10));
    pictures.apply(moved(
        1,
        PictureChange {
            relative: true,
            ..linked(2, 3)
        },
    ));
    assert_eq!(at(&pictures, 1), (107, 18));
    assert!(pictures.get(1).unwrap().link_to_scroll);
}

#[test]
fn a_move_with_the_link_of_an_unlinked_picture_links_it_at_the_camera() {
    let mut pictures = Pictures::new();
    pictures.apply(show(1, 5, 5));
    pictures.set_camera((100, 10));
    pictures.apply(moved(1, linked(20, 30)));
    assert_eq!(at(&pictures, 1), (120, 40));
    assert!(pictures.get(1).unwrap().link_to_scroll);
}

#[test]
fn an_absolute_move_that_clears_the_link_stores_the_given_position() {
    let mut pictures = Pictures::new();
    pictures.set_camera((100, 10));
    pictures.apply(show_with(1, linked(0, 0)));
    pictures.set_camera((130, 15));
    let unlink = PictureChange {
        x: Some(250),
        y: Some(50),
        ..PictureChange::default()
    };
    pictures.apply(moved(1, unlink));
    assert_eq!(at(&pictures, 1), (250, 50));
    assert!(!pictures.get(1).unwrap().link_to_scroll);
}

#[test]
fn a_relative_move_that_clears_the_link_keeps_the_picture_on_screen() {
    // The UTF-8 3.x game map 187 event 2, "自販機明かり": `150` relative, no link,
    // x and y not given, on picture -1945 shown linked at map (0, 32).
    // The offset is 0, so the picture goes to `0 - cam` from (0, 32):
    // the screen position it had, (-cam_x, 32 - cam_y).
    let mut pictures = Pictures::new();
    pictures.set_camera((0, 48));
    pictures.apply(show_with(1, linked(0, -16)));
    assert_eq!(at(&pictures, 1), (0, 32));
    pictures.set_camera((141, 26));
    pictures.apply(moved(
        1,
        PictureChange {
            relative: true,
            ..PictureChange::default()
        },
    ));
    assert_eq!(at(&pictures, 1), (-141, 6));
    assert!(!pictures.get(1).unwrap().link_to_scroll);
    // It stays where it is while the camera moves on.
    pictures.set_camera((229, 2));
    pictures.tick();
    assert_eq!(at(&pictures, 1), (-141, 6));
}

#[test]
fn a_relative_move_that_clears_the_link_converts_the_offset() {
    let mut pictures = Pictures::new();
    pictures.set_camera((100, 10));
    pictures.apply(show_with(1, linked(0, 0)));
    pictures.set_camera((130, 15));
    pictures.apply(moved(
        1,
        PictureChange {
            x: Some(4),
            y: Some(6),
            relative: true,
            ..PictureChange::default()
        },
    ));
    assert_eq!(at(&pictures, 1), (100 + 4 - 130, 10 + 6 - 15));
}

#[test]
fn a_link_preserving_move_keeps_the_link_and_the_given_position() {
    // The 3.3x move function neither reads the link bit nor adds the
    // camera: the position is the picture's new map position as given.
    let mut pictures = Pictures::new();
    pictures.set_camera((100, 10));
    pictures.apply(show_with(1, linked(0, 0)));
    assert_eq!(at(&pictures, 1), (100, 10));
    pictures.set_camera((300, 40));
    pictures.apply(moved(
        1,
        PictureChange {
            x: Some(150),
            y: Some(25),
            preserve_link: true,
            ..PictureChange::default()
        },
    ));
    assert_eq!(at(&pictures, 1), (150, 25));
    assert!(pictures.get(1).unwrap().link_to_scroll);
}

#[test]
fn a_link_preserving_relative_move_of_a_linked_picture_keeps_its_offset() {
    // Unlike a plain relative move that clears the link, the offset is not
    // converted against the camera.
    let mut pictures = Pictures::new();
    pictures.set_camera((100, 10));
    pictures.apply(show_with(1, linked(0, 0)));
    pictures.set_camera((130, 15));
    pictures.apply(moved(
        1,
        PictureChange {
            x: Some(5),
            y: Some(7),
            relative: true,
            preserve_link: true,
            ..PictureChange::default()
        },
    ));
    assert_eq!(at(&pictures, 1), (105, 17));
    assert!(pictures.get(1).unwrap().link_to_scroll);
}

#[test]
fn a_link_preserving_move_leaves_an_unlinked_picture_unlinked() {
    let mut pictures = Pictures::new();
    pictures.set_camera((100, 10));
    pictures.apply(show(1, 5, 5));
    pictures.apply(moved(
        1,
        PictureChange {
            x: Some(20),
            y: Some(30),
            preserve_link: true,
            ..linked(20, 30)
        },
    ));
    assert_eq!(at(&pictures, 1), (20, 30));
    assert!(!pictures.get(1).unwrap().link_to_scroll);
}

#[test]
fn a_show_over_a_linked_picture_follows_the_same_rules() {
    let mut pictures = Pictures::new();
    pictures.set_camera((100, 10));
    pictures.apply(show_with(1, linked(0, 0)));
    pictures.set_camera((130, 15));
    pictures.apply(show(1, 7, 8));
    assert_eq!(at(&pictures, 1), (7, 8), "absolute: as given");
    assert!(!pictures.get(1).unwrap().link_to_scroll);
}

#[test]
fn a_delayed_linked_show_uses_the_camera_when_it_runs() {
    let mut pictures = Pictures::new();
    pictures.set_camera((10, 10));
    let mut command = show_with(1, linked(1, 2));
    command.delay = 2;
    pictures.apply(command);
    pictures.set_camera((40, 50));
    // The first tick is the end of the frame that queued it.
    pictures.tick();
    pictures.tick();
    assert!(pictures.get(1).is_none(), "not yet: two frames later");
    pictures.tick();
    assert_eq!(at(&pictures, 1), (41, 52));
}

#[test]
fn z_order_survives_shows_and_moves_until_erased() {
    let mut pictures = Pictures::new();
    pictures.apply(show(5, 10, 20));
    assert_eq!(pictures.get(5).unwrap().z_order, 0, "a new picture");
    pictures.apply(PictureCommand {
        ids: (4, 6),
        delay: 0,
        action: PictureAction::Effect(PictureEffect::ZOrder(3)),
    });
    assert_eq!(pictures.get(4), None, "not shown: not created");
    let x = |x| PictureChange {
        x: Some(x),
        ..PictureChange::default()
    };
    // Neither a move (command 150) nor a show over the picture writes
    // Game.exe's order.
    pictures.apply(moved(5, x(30)));
    pictures.apply(show(5, 0, 0));
    assert_eq!(pictures.get(5).unwrap().z_order, 3);
    // Erased and shown again: a new picture.
    pictures.apply(erase((5, 5), 0));
    pictures.apply(show(5, 0, 0));
    assert_eq!(pictures.get(5).unwrap().z_order, 0);
}

#[test]
fn shows_moves_and_erases() {
    let mut pictures = Pictures::new();
    pictures.apply(show(5, 10, 20));
    assert_eq!((look(&pictures, 5).x, look(&pictures, 5).y), (10, 20));
    assert_eq!(look(&pictures, 5).opacity, 255);
    pictures.apply(moved(
        5,
        PictureChange {
            x: Some(30),
            ..PictureChange::default()
        },
    ));
    assert_eq!(look(&pictures, 5).x, 30, "a 0-tick move is instant");
    assert_eq!(look(&pictures, 5).y, 20, "unset values are kept");
    pictures.apply(erase((5, 5), 0));
    assert!(pictures.is_empty());
    // Moving or erasing a missing picture does nothing.
    pictures.apply(moved(9, PictureChange::default()));
    pictures.apply(erase((9, 9), 4));
    assert!(pictures.is_empty());
}

#[test]
fn moves_interpolate_over_their_ticks() {
    let mut pictures = Pictures::new();
    pictures.apply(show(1, 0, 100));
    pictures.apply(moved(
        1,
        PictureChange {
            x: Some(40),
            opacity: Some(55),
            duration: 4,
            ..PictureChange::default()
        },
    ));
    assert!(pictures.get(1).unwrap().is_moving());
    let mut xs = Vec::new();
    for _ in 0..5 {
        pictures.tick();
        xs.push((look(&pictures, 1).x, look(&pictures, 1).opacity));
    }
    assert_eq!(xs, [(10, 205), (20, 155), (30, 105), (40, 55), (40, 55)]);
    assert!(!pictures.get(1).unwrap().is_moving());
    // Relative moves add to the position; a move over an unfinished one first steps it one
    // frame, then adds to where that leaves the picture, not to the destination it never
    // reached.
    let step = PictureChange {
        x: Some(-5),
        y: Some(5),
        relative: true,
        duration: 10,
        ..PictureChange::default()
    };
    pictures.apply(moved(1, step.clone()));
    pictures.tick();
    pictures.tick();
    let (now_x, now_y) = at(&pictures, 1);
    assert_eq!((now_x, now_y), (39, 101), "two of ten frames in");
    pictures.apply(moved(1, step));
    let target = pictures.get(1).unwrap().target();
    // The third frame of ten is at (38, 102).
    assert_eq!((target.x, target.y), (33, 107));
    // Back to back, no frame between: the second one still steps the first a frame.
    let mut pictures = Pictures::new();
    pictures.apply(show(1, 10, 100));
    let step = PictureChange {
        x: Some(15),
        y: Some(5),
        relative: true,
        duration: 10,
        ..PictureChange::default()
    };
    pictures.apply(moved(1, step.clone()));
    pictures.apply(moved(1, step));
    let target = pictures.get(1).unwrap().target();
    assert_eq!((target.x, target.y), (27, 106));
}

#[test]
fn a_loop_of_relative_moves_leads_its_ground_by_one_step_and_settles_on_it() {
    // A gravity loop: every 2 frames, Move(dur = 5, rel = (0, ground - current y)). The
    // move steps the one it interrupts before it adds, so the target leads the ground by
    // that step; the lead does not compound, and shrinks to nothing.
    let ground = 460;
    let mut pictures = Pictures::new();
    pictures.apply(show(300, 50, 400));
    let mut targets = Vec::new();
    for frame in 0..16 {
        if frame % 2 == 0 {
            let (_, y) = at(&pictures, 300);
            pictures.apply(moved(
                300,
                PictureChange {
                    x: Some(0),
                    y: Some(ground - y),
                    relative: true,
                    duration: 5,
                    ..PictureChange::default()
                },
            ));
            targets.push(pictures.get(300).unwrap().target().y);
        }
        pictures.tick();
    }
    assert_eq!(targets, [460, 472, 467, 462, 459, 460, 460, 460]);
    // With the loop stopped, the last move runs out on the ground.
    for _ in 0..5 {
        pictures.tick();
    }
    assert_eq!(at(&pictures, 300), (50, ground));
}

#[test]
fn an_interrupted_move_keeps_the_destinations_it_does_not_change() {
    // A fade to 55 interrupted by a move of the position alone still ends at 55.
    let mut pictures = Pictures::new();
    pictures.apply(show(1, 0, 0));
    pictures.apply(moved(
        1,
        PictureChange {
            opacity: Some(55),
            duration: 10,
            ..PictureChange::default()
        },
    ));
    pictures.tick();
    pictures.apply(moved(
        1,
        PictureChange {
            x: Some(7),
            y: Some(0),
            relative: true,
            duration: 4,
            ..PictureChange::default()
        },
    ));
    assert_eq!(pictures.get(1).unwrap().target().opacity, 55);
}

#[test]
fn moves_delays_and_effects_count_down_by_the_frame_step() {
    // 30 frames a second halve
    // every picture countdown.
    let mut pictures = Pictures::new();
    pictures.apply(show(1, 0, 100));
    pictures.apply(moved(
        1,
        PictureChange {
            x: Some(40),
            duration: 4,
            ..PictureChange::default()
        },
    ));
    let mut xs = Vec::new();
    for _ in 0..3 {
        pictures.tick_measured_by(None, 2);
        xs.push(look(&pictures, 1).x);
    }
    assert_eq!(xs, [20, 40, 40], "four frames in two ticks");
    assert!(!pictures.get(1).unwrap().is_moving());
    // A delay of 4 frames counts down on the first two ticks and runs on the
    // third, not the fifth.
    let mut delayed = erase((1, 1), 0);
    delayed.delay = 4;
    pictures.apply(delayed);
    pictures.tick_measured_by(None, 2);
    pictures.tick_measured_by(None, 2);
    assert!(pictures.get(1).is_some());
    pictures.tick_measured_by(None, 2);
    assert!(pictures.get(1).is_none());
    // A step of 0 counts as 1, as the engine never divides by it.
    pictures.apply(show(2, 0, 0));
    pictures.apply(erase((2, 2), 2));
    pictures.tick_measured_by(None, 0);
    assert!(pictures.get(2).is_some());
    pictures.tick_measured_by(None, 0);
    assert!(pictures.get(2).is_none());
}

#[test]
fn auto_pattern_switches_the_shown_pattern_of_existing_pictures_in_range() {
    use crate::picture_effect::{PatternMode, PictureEffect};
    let mut pictures = Pictures::new();
    pictures.apply(show(1, 0, 0));
    pictures.apply(show(2, 0, 0));
    // Pictures 1..=3, 3 not shown: it gets nothing, and shows later
    // as it would have anyway.
    pictures.apply(PictureCommand {
        ids: (1, 3),
        delay: 0,
        action: PictureAction::Effect(PictureEffect::AutoPattern {
            first: 2,
            last: 4,
            interval: 2,
            mode: PatternMode::Loop,
        }),
    });
    pictures.apply(show(3, 0, 0));
    let shown = |pictures: &Pictures, id| pictures.get(id).unwrap().shown_pattern();
    assert_eq!(
        (
            shown(&pictures, 1),
            shown(&pictures, 2),
            shown(&pictures, 3)
        ),
        (2, 2, 1)
    );
    for _ in 0..2 {
        pictures.tick();
    }
    assert_eq!(
        (
            shown(&pictures, 1),
            shown(&pictures, 2),
            shown(&pictures, 3)
        ),
        (3, 3, 1)
    );
    // An erase removes the effect with the picture.
    pictures.apply(erase((1, 1), 0));
    pictures.apply(show(1, 0, 0));
    assert_eq!(shown(&pictures, 1), 1);
    // A move's pattern is kept under the switch, which still shows.
    pictures.apply(moved(
        2,
        PictureChange {
            pattern: Some(7),
            ..PictureChange::default()
        },
    ));
    assert_eq!(pictures.get(2).unwrap().pattern, 7);
    assert_eq!(shown(&pictures, 2), 3);
}

#[test]
fn timed_erase_fades_then_removes() {
    let mut pictures = Pictures::new();
    pictures.apply(show(1, 0, 0));
    pictures.apply(erase((1, 1), 2));
    pictures.tick();
    assert_eq!(look(&pictures, 1).opacity, 127);
    pictures.tick();
    assert!(pictures.get(1).is_none());
}

#[test]
fn a_move_does_not_bring_back_a_picture_that_is_fading_out() {
    let mut pictures = Pictures::new();
    pictures.apply(show(1, 0, 0));
    pictures.apply(erase((1, 1), 2));
    pictures.apply(moved(
        1,
        PictureChange {
            duration: 4,
            ..PictureChange::default()
        },
    ));
    pictures.tick();
    assert_eq!(look(&pictures, 1).opacity, 127, "the fade goes on");
    pictures.tick();
    assert!(pictures.get(1).is_none(), "erased all the same");
}

#[test]
fn a_show_brings_back_a_picture_that_is_fading_out() {
    // a save screen that fades its pictures out, saves, and shows them again inside the fade.
    let mut pictures = Pictures::new();
    pictures.apply(show(1, 0, 0));
    pictures.apply(erase((1, 1), 4));
    pictures.tick();
    pictures.apply(show(1, 10, 20));
    for _ in 0..8 {
        pictures.tick();
    }
    let picture = pictures
        .get(1)
        .expect("the new show is not erased by the old fade");
    assert_eq!((picture.look.x, picture.look.y), (10, 20));
    assert_eq!(picture.look.opacity, 255);
}

#[test]
fn ranges_and_delays() {
    let mut pictures = Pictures::new();
    for id in [10, 11, 12, 20] {
        pictures.apply(show(id, id, 0));
    }
    // Game.exe orders an erase range low first, as for every other operation.
    pictures.apply(erase((12, 10), 0));
    let ids: Vec<i32> = pictures.iter().map(|(id, _)| id).collect();
    assert_eq!(ids, [20], "a descending range erases both ends and between");
    for id in [10, 11, 12] {
        pictures.apply(show(id, id, 0));
    }
    pictures.apply(erase((10, 12), 0));
    let ids: Vec<i32> = pictures.iter().map(|(id, _)| id).collect();
    assert_eq!(ids, [20], "ranges include both ends");
    // A delayed erase waits its ticks; reset delay cancels it.
    let mut delayed = erase((20, 20), 0);
    delayed.delay = 2;
    pictures.apply(delayed.clone());
    pictures.tick();
    pictures.tick();
    assert!(pictures.get(20).is_some());
    pictures.tick();
    assert!(pictures.get(20).is_none());
    pictures.apply(show(20, 0, 0));
    pictures.apply(delayed);
    pictures.apply(PictureCommand {
        ids: (0, 99),
        delay: 0,
        action: PictureAction::ResetDelay,
    });
    for _ in 0..5 {
        pictures.tick();
    }
    assert!(pictures.get(20).is_some());
}

#[test]
fn erase_move_effect_and_reset_delay_reach_pictures_past_the_show_cap() {
    let mut pictures = Pictures::new();
    for id in [100, 250_000, 3_900_000] {
        pictures.apply(show(id, 1, 1));
    }
    pictures.apply(show(5, 1, 1));
    // A wide move and effect reach every existing picture in the range.
    pictures.apply(PictureCommand {
        ids: (100, 3_999_999),
        delay: 0,
        action: PictureAction::Move(PictureChange {
            x: Some(77),
            ..PictureChange::default()
        }),
    });
    pictures.apply(PictureCommand {
        ids: (100, 3_999_999),
        delay: 0,
        action: PictureAction::Effect(PictureEffect::ZOrder(9)),
    });
    for id in [100, 250_000, 3_900_000] {
        let picture = pictures.get(id).unwrap();
        assert_eq!(picture.target().x, 77, "moved {id}");
        assert_eq!(picture.z_order, 9, "effect {id}");
    }
    assert_ne!(pictures.get(5).unwrap().target().x, 77, "outside the range");
    // A delayed command on a far picture is cancelled by a wide reset.
    let mut delayed = erase((3_900_000, 3_900_000), 0);
    delayed.delay = 2;
    pictures.apply(delayed);
    pictures.apply(PictureCommand {
        ids: (100, 3_999_999),
        delay: 0,
        action: PictureAction::ResetDelay,
    });
    for _ in 0..3 {
        pictures.tick();
    }
    assert!(pictures.get(3_900_000).is_some());
    // A wide erase removes them all, and nothing outside it.
    pictures.apply(erase((100, 3_999_999), 0));
    let ids: Vec<i32> = pictures.iter().map(|(id, _)| id).collect();
    assert_eq!(ids, [5]);
}

#[test]
fn a_range_show_stays_bounded() {
    let mut pictures = Pictures::new();
    let mut command = show(0, 0, 0);
    command.ids = (0, 3_000_000);
    pictures.apply(command);
    assert_eq!(pictures.len(), 100_000, "only Show creates pictures");
}

#[test]
fn shows_fade_in_and_keep_values_over_an_existing_picture() {
    let mut pictures = Pictures::new();
    let mut command = show(3, 8, 8);
    if let PictureAction::Show { change, .. } = &mut command.action {
        change.duration = 2;
        change.anchor = Some(Anchor::Center);
    }
    pictures.apply(command);
    assert_eq!(look(&pictures, 3).opacity, 0);
    assert_eq!(pictures.get(3).unwrap().anchor, Anchor::Center);
    pictures.tick();
    pictures.tick();
    assert_eq!(look(&pictures, 3).opacity, 255);
    // Shown again with "same" values: position and anchor stay, the
    // source changes.
    pictures.apply(PictureCommand {
        ids: (3, 3),
        delay: 0,
        action: PictureAction::Show {
            source: file("Picture/B.png"),
            change: PictureChange::default(),
        },
    });
    let picture = pictures.get(3).unwrap();
    assert_eq!((picture.look.x, picture.anchor), (8, Anchor::Center));
    assert_eq!(picture.source, file("Picture/B.png"));
}

#[test]
fn effects_reach_shown_pictures_and_end_with_them() {
    let mut pictures = Pictures::new();
    pictures.apply(show(1, 0, 0));
    pictures.apply(show(2, 0, 0));
    let mut shift = PictureCommand {
        ids: (1, 5),
        delay: 0,
        action: PictureAction::Effect(PictureEffect::Shift {
            x: 7,
            y: 3,
            duration: 0,
        }),
    };
    pictures.apply(shift.clone());
    assert_eq!(pictures.get(1).unwrap().effects.offset(), (7, 3));
    assert_eq!(pictures.get(2).unwrap().effects.offset(), (7, 3));
    // Delayed like any picture command.
    shift.ids = (1, 1);
    shift.delay = 1;
    shift.action = PictureAction::Effect(PictureEffect::Shift {
        x: 0,
        y: 0,
        duration: 0,
    });
    pictures.apply(shift);
    assert_eq!(pictures.get(1).unwrap().effects.offset(), (7, 3));
    pictures.tick();
    assert_eq!(pictures.get(1).unwrap().effects.offset(), (7, 3));
    pictures.tick();
    assert_eq!(pictures.get(1).unwrap().effects.offset(), (0, 0));
    // Erased and shown again: a fresh picture without effects.
    pictures.apply(erase((2, 2), 0));
    pictures.apply(show(2, 0, 0));
    assert!(pictures.get(2).unwrap().effects.is_idle());
}

/// Field 8 over a centered 64 x 32 picture at (100, 50) zoomed to 50 %:
/// the box is x 84..116, y 42..58.
fn hover_pictures(free: Option<Corners>) -> Pictures {
    let mut pictures = Pictures::new();
    pictures.apply(PictureCommand {
        ids: (1, 1),
        delay: 0,
        action: PictureAction::Show {
            source: file("Picture/A.png"),
            change: PictureChange {
                anchor: Some(Anchor::Center),
                x: Some(100),
                y: Some(50),
                zoom_width: Some(50),
                zoom_height: Some(50),
                ..PictureChange::default()
            },
        },
    });
    if let Some(corners) = free {
        pictures.apply_measured(moved(1, self::free(corners, 0)), Some(&FixedMetrics));
    }
    pictures
}

fn hover(pictures: &Pictures, id: i32, mouse: (i32, i32)) -> Option<i32> {
    picture_info(
        id,
        pictures.get(id),
        picture_field::MOUSE_HOVER,
        Some(&FixedMetrics),
        mouse,
    )
}

#[test]
fn hover_is_one_inside_the_anchored_zoomed_box() {
    let pictures = hover_pictures(None);
    assert_eq!(hover(&pictures, 1, (100, 50)), Some(1));
    // The top-left edge is in, the bottom-right edge is out.
    assert_eq!(hover(&pictures, 1, (84, 42)), Some(1));
    assert_eq!(hover(&pictures, 1, (115, 57)), Some(1));
    assert_eq!(hover(&pictures, 1, (116, 50)), Some(0));
    assert_eq!(hover(&pictures, 1, (100, 58)), Some(0));
    assert_eq!(hover(&pictures, 1, (83, 50)), Some(0));
    assert_eq!(hover(&pictures, 1, (100, 41)), Some(0));
}

#[test]
fn hover_reads_minus_one_without_a_picture() {
    let pictures = hover_pictures(None);
    assert_eq!(hover(&pictures, 2, (100, 50)), Some(-1));
}

#[test]
fn hover_is_zero_when_the_picture_cannot_be_measured() {
    let pictures = hover_pictures(None);
    let blind = picture_info(
        1,
        pictures.get(1),
        picture_field::MOUSE_HOVER,
        None,
        (100, 50),
    );
    assert_eq!(blind, Some(0));
}

#[test]
fn hover_follows_the_corners_of_a_free_transform() {
    // A parallelogram: top edge 0..40 at y 0, bottom edge 20..60 at y 30.
    let pictures = hover_pictures(Some([(0, 0), (40, 0), (20, 30), (60, 30)]));
    assert_eq!(hover(&pictures, 1, (30, 15)), Some(1));
    assert_eq!(hover(&pictures, 1, (45, 15)), Some(1));
    // Inside the bounding box but outside the slanted left edge.
    assert_eq!(hover(&pictures, 1, (5, 25)), Some(0));
    assert_eq!(hover(&pictures, 1, (100, 15)), Some(0));
}

#[test]
fn anchors_offset_the_box() {
    assert_eq!(Anchor::TopLeft.top_left_offset(10, 6), (0, 0));
    assert_eq!(Anchor::Center.top_left_offset(10, 6), (-5, -3));
    assert_eq!(Anchor::BottomLeft.top_left_offset(10, 6), (0, -6));
    assert_eq!(Anchor::TopRight.top_left_offset(10, 6), (-10, 0));
    assert_eq!(Anchor::BottomRight.top_left_offset(10, 6), (-10, -6));
    assert_eq!(Anchor::TopCenter.top_left_offset(10, 6), (-5, 0));
    assert_eq!(Anchor::BottomCenter.top_left_offset(10, 6), (-5, -6));
    assert_eq!(Anchor::from_code(7), None);
}

#[test]
fn a_mirrored_box_stands_on_the_other_side_of_the_anchor() {
    let all = [
        Anchor::TopLeft,
        Anchor::Center,
        Anchor::BottomLeft,
        Anchor::TopRight,
        Anchor::BottomRight,
        Anchor::TopCenter,
        Anchor::BottomCenter,
    ];
    // Unmirrored is the plain offset, whatever the anchor.
    for anchor in all {
        assert_eq!(
            anchor.mirrored_top_left_offset(10, 6, (false, false)),
            anchor.top_left_offset(10, 6)
        );
    }
    // Game.exe's box is `X - share * signed size`: the side the anchor is on flips.
    assert_eq!(
        Anchor::TopLeft.mirrored_top_left_offset(10, 6, (true, false)),
        (-10, 0)
    );
    assert_eq!(
        Anchor::BottomRight.mirrored_top_left_offset(10, 6, (true, false)),
        (0, -6)
    );
    assert_eq!(
        Anchor::BottomRight.mirrored_top_left_offset(10, 6, (false, true)),
        (-10, 0)
    );
    assert_eq!(
        Anchor::BottomRight.mirrored_top_left_offset(10, 6, (true, true)),
        (0, 0)
    );
    assert_eq!(
        Anchor::TopRight.mirrored_top_left_offset(10, 6, (true, false)),
        (0, 0)
    );
    // A centred box stays centred.
    assert_eq!(
        Anchor::Center.mirrored_top_left_offset(10, 6, (true, true)),
        (-5, -3)
    );
    assert_eq!(
        Anchor::BottomCenter.mirrored_top_left_offset(10, 6, (true, false)),
        (-5, -6)
    );
}

/// Images 64 x 32 ("Picture/A.png") and nothing else; text 8 px per
/// character, 8 px per line.
struct FixedMetrics;

impl PictureMetrics for FixedMetrics {
    fn image_size(&self, file: &str) -> Option<(u32, u32)> {
        (file == "Picture/A.png").then_some((64, 32))
    }

    fn text_size(&self, text: &ExpandedText) -> (u32, u32) {
        let widest = text.lines.iter().map(|l| l.text.len()).max().unwrap_or(0);
        let width = u32::try_from(widest).unwrap() * 8;
        (width, u32::try_from(text.lines.len()).unwrap() * 8)
    }
}

fn info(pictures: &Pictures, id: i32, field: i32) -> Option<i32> {
    picture_info(id, pictures.get(id), field, Some(&FixedMetrics), (0, 0))
}

#[test]
fn info_reads_a_missing_picture_as_minus_one_but_not_in_use() {
    let pictures = Pictures::new();
    assert_eq!(info(&pictures, 5, picture_field::X), Some(-1));
    assert_eq!(info(&pictures, 5, picture_field::WIDTH), Some(-1));
    assert_eq!(info(&pictures, 5, picture_field::IN_USE), Some(0));
    // Answered without metrics too.
    assert_eq!(
        picture_info(1, None, picture_field::HEIGHT, None, (0, 0)),
        Some(-1)
    );
}

#[test]
fn info_reads_the_current_look() {
    use picture_field::{ANGLE, IN_USE, OPACITY, PATTERN, SCALE, SCALE_HEIGHT, SCALE_WIDTH, X, Y};
    let mut pictures = Pictures::new();
    pictures.apply(show(1, 10, 20));
    pictures.apply(moved(
        1,
        PictureChange {
            x: Some(30),
            pattern: Some(3),
            zoom_width: Some(100),
            zoom_height: Some(50),
            angle: Some(90),
            duration: 2,
            ..PictureChange::default()
        },
    ));
    pictures.tick();
    // Halfway through the move.
    let read = |field| info(&pictures, 1, field);
    assert_eq!((read(X), read(Y)), (Some(20), Some(20)));
    assert_eq!(
        (read(PATTERN), read(OPACITY), read(ANGLE)),
        (Some(3), Some(255), Some(45))
    );
    assert_eq!(
        (read(SCALE_WIDTH), read(SCALE_HEIGHT)),
        (Some(100), Some(75))
    );
    // The width scale is 100: the height scale is read instead.
    assert_eq!(read(SCALE), Some(75));
    assert_eq!(read(IN_USE), Some(1));
    // Not a string picture.
    assert_eq!(read(picture_field::STRING_DONE), Some(-1));
}

#[test]
fn info_reads_the_color_percentages_of_fields_27_to_29() {
    use picture_field::{COLOR_B, COLOR_G, COLOR_R};
    assert_eq!((COLOR_R, COLOR_G, COLOR_B), (27, 28, 29));
    let mut pictures = Pictures::new();
    pictures.apply(show(1, 0, 0));
    // Unchanged by default.
    let read = |pictures: &Pictures, id| [COLOR_R, COLOR_G, COLOR_B].map(|f| info(pictures, id, f));
    assert_eq!(read(&pictures, 1), [Some(100); 3]);
    pictures.apply(moved(
        1,
        PictureChange {
            color: Some([200, 0, 50]),
            duration: 2,
            ..PictureChange::default()
        },
    ));
    pictures.tick();
    // Halfway through the move: the interpolated percentages.
    assert_eq!(read(&pictures, 1), [Some(150), Some(50), Some(75)]);
    pictures.tick();
    assert_eq!(read(&pictures, 1), [Some(200), Some(0), Some(50)]);
    // No picture: -1, as for every field but "Picture in Use?".
    assert_eq!(read(&pictures, 9), [Some(-1); 3]);
    assert_eq!(
        picture_info(1, None, COLOR_R, None, (0, 0)),
        Some(-1),
        "answered without metrics too"
    );
}

#[test]
fn info_sizes_cells_and_text_unscaled_and_windows_by_their_target_zoom() {
    use picture_field::{HEIGHT, WIDTH};
    let mut pictures = Pictures::new();
    let zoomed = PictureChange {
        divisions: Some((4, 2)),
        zoom_width: Some(200),
        zoom_height: Some(50),
        ..PictureChange::default()
    };
    let show_source = |id, source| PictureCommand {
        ids: (id, id),
        delay: 0,
        action: PictureAction::Show {
            source,
            change: zoomed.clone(),
        },
    };
    pictures.apply(show_source(1, file("Picture/A.png")));
    pictures.apply(show_source(2, file("Picture/Missing.png")));
    let text = crate::text_codes::expand("HP\n2000", |_, _| None);
    pictures.apply(show_source(3, PictureSource::Text(text)));
    let window = PictureSource::Window {
        file: "SystemFile/WindowBase.png".to_owned(),
        width: 120,
        height: 33,
    };
    pictures.apply(show_source(4, window));
    let size = |id| (info(&pictures, id, WIDTH), info(&pictures, id, HEIGHT));
    // One cell of 64 x 32 cut 4 x 2, zoom ignored.
    assert_eq!(size(1), (Some(16), Some(16)));
    assert_eq!(size(2), (Some(0), Some(0)), "image not measured");
    // Two lines, the widest 4 characters.
    assert_eq!(size(3), (Some(32), Some(16)));
    // "String Display Done?": -1 unless a string picture, which is not done on the frame of
    // its show (nothing typed before the first tick).
    let done = |pictures: &Pictures, id| info(pictures, id, picture_field::STRING_DONE);
    assert_eq!(
        (done(&pictures, 1), done(&pictures, 3), done(&pictures, 4)),
        (Some(-1), Some(0), Some(-1))
    );
    let mut ticked = pictures.clone();
    ticked.tick();
    assert_eq!(done(&ticked, 3), Some(1));
    // 120 x 200 % and 33 x 50 %, truncated.
    assert_eq!(size(4), (Some(240), Some(16)));
    // No host to measure with: 0, not an unanswered read.
    assert_eq!(
        picture_info(1, pictures.get(1), WIDTH, None, (0, 0)),
        Some(0)
    );
    assert_eq!(
        picture_info(1, pictures.get(1), HEIGHT, None, (0, 0)),
        Some(0)
    );
}

#[test]
fn info_reads_the_z_order_at_23_and_no_video_state() {
    use picture_field::{VIDEO_DURATION, VIDEO_POSITION, Z_ORDER};
    assert_eq!(
        (VIDEO_POSITION, VIDEO_DURATION, Z_ORDER),
        (21, 22, 23),
        "the editor's order"
    );
    let mut pictures = Pictures::new();
    pictures.apply(show(1, 0, 0));
    pictures.apply(PictureCommand {
        ids: (1, 1),
        delay: 0,
        action: PictureAction::Effect(PictureEffect::ZOrder(7)),
    });
    assert_eq!(info(&pictures, 1, Z_ORDER), Some(7));
    // The engine plays no video: its position and length read 0.
    assert_eq!(info(&pictures, 1, VIDEO_POSITION), Some(0));
    assert_eq!(info(&pictures, 1, VIDEO_DURATION), Some(0));
    // Past the table: still unanswered.
    assert_eq!(info(&pictures, 1, 36), None);
}

/// A host that plays the video `Picture/V.ogv` under picture 5 only.
struct VideoMetrics;

impl PictureMetrics for VideoMetrics {
    fn image_size(&self, _: &str) -> Option<(u32, u32)> {
        None
    }

    fn text_size(&self, _: &ExpandedText) -> (u32, u32) {
        (0, 0)
    }

    fn video_timing(&self, id: i32, file: &str) -> Option<(i32, i32)> {
        (id == 5 && file == "Picture/V.ogv").then_some((1500, 60_030))
    }
}

#[test]
fn info_reads_a_playing_videos_timing_from_the_host() {
    use picture_field::{VIDEO_DURATION, VIDEO_POSITION};
    let mut pictures = Pictures::new();
    for (id, name) in [
        (5, "Picture/V.ogv"),
        (6, "Picture/V.ogv"),
        (7, "Picture/Other.png"),
    ] {
        pictures.apply(PictureCommand {
            ids: (id, id),
            delay: 0,
            action: PictureAction::Show {
                source: file(name),
                change: PictureChange::default(),
            },
        });
    }
    let read = |id: i32, field: i32, metrics: Option<&dyn PictureMetrics>| {
        picture_info(id, pictures.get(id), field, metrics, (0, 0))
    };
    let host: &dyn PictureMetrics = &VideoMetrics;
    assert_eq!(read(5, VIDEO_POSITION, Some(host)), Some(1500));
    assert_eq!(read(5, VIDEO_DURATION, Some(host)), Some(60_030));
    // Another ID, another file, no host: nothing plays, both fields read 0.
    assert_eq!(read(6, VIDEO_POSITION, Some(host)), Some(0));
    assert_eq!(read(7, VIDEO_DURATION, Some(host)), Some(0));
    assert_eq!(read(5, VIDEO_DURATION, None), Some(0));
    // The default hook plays nothing.
    assert_eq!(FixedMetrics.video_timing(5, "Picture/V.ogv"), None);
}

const QUAD: Corners = [(0, 0), (40, 0), (0, 30), (40, 30)];

fn free(corners: Corners, duration: u32) -> PictureChange {
    PictureChange {
        free_transform: Some(corners),
        duration,
        ..PictureChange::default()
    }
}

fn corner_fields(pictures: &Pictures, id: i32) -> Vec<Option<i32>> {
    (13..=20).map(|field| info(pictures, id, field)).collect()
}

#[test]
fn a_new_free_transform_picture_fades_in_with_its_corners_in_place() {
    let mut pictures = Pictures::new();
    pictures.apply(PictureCommand {
        ids: (1, 1),
        delay: 0,
        action: PictureAction::Show {
            source: file("Picture/A.png"),
            change: free(QUAD, 4),
        },
    });
    let picture = pictures.get(1).unwrap();
    assert_eq!(picture.look.free_transform, Some(QUAD));
    assert_eq!(picture.look.opacity, 0);
    assert_eq!(
        corner_fields(&pictures, 1),
        [0, 0, 40, 0, 0, 30, 40, 30].map(Some)
    );
    // X and Y: the middle of the corners.
    assert_eq!(info(&pictures, 1, picture_field::X), Some(20));
    assert_eq!(info(&pictures, 1, picture_field::Y), Some(15));
    // A plain picture reads -1 there.
    pictures.apply(show(2, 5, 5));
    assert_eq!(corner_fields(&pictures, 2), [Some(-1); 8]);
}

#[test]
fn free_transform_moves_interpolate_every_corner_toward_the_target() {
    let mut pictures = Pictures::new();
    pictures.apply(PictureCommand {
        ids: (1, 1),
        delay: 0,
        action: PictureAction::Show {
            source: file("Picture/A.png"),
            change: free(QUAD, 0),
        },
    });
    let target = [(-3, 0), (43, 0), (0, 33), (40, 30)];
    pictures.apply(moved(1, free(target, 2)));
    pictures.tick();
    // Drawn: `dest + (start - dest) * 1 / 2` in integers (toward the
    // target); read by 124 in floating point, then truncated.
    let picture = pictures.get(1).unwrap();
    assert_eq!(
        picture.look.free_transform,
        Some([(-2, 0), (42, 0), (0, 32), (40, 30)])
    );
    assert_eq!(
        corner_fields(&pictures, 1),
        [-1, 0, 41, 0, 0, 31, 40, 30].map(Some)
    );
    pictures.tick();
    assert_eq!(pictures.get(1).unwrap().look.free_transform, Some(target));
    assert_eq!(
        corner_fields(&pictures, 1),
        [-3, 0, 43, 0, 0, 33, 40, 30].map(Some)
    );
}

#[test]
fn a_picture_turned_free_transform_starts_from_its_box() {
    let mut pictures = Pictures::new();
    // 64 x 32 centered at (100, 50), zoomed 50 %: a 32 x 16 box.
    pictures.apply(PictureCommand {
        ids: (1, 1),
        delay: 0,
        action: PictureAction::Show {
            source: file("Picture/A.png"),
            change: PictureChange {
                anchor: Some(Anchor::Center),
                x: Some(100),
                y: Some(50),
                zoom_width: Some(50),
                zoom_height: Some(50),
                ..PictureChange::default()
            },
        },
    });
    let command = moved(1, free(QUAD, 4));
    pictures.apply_measured(command, Some(&FixedMetrics));
    let picture = pictures.get(1).unwrap();
    // Far edges half a pixel further, truncated: 100 - 16 + 32 + 0.5.
    assert_eq!(
        picture.look.free_transform,
        Some([(84, 42), (116, 42), (84, 58), (116, 58)])
    );
    assert_eq!(picture.target().free_transform, Some(QUAD));
    // The position, zoom and angle stay.
    assert_eq!((picture.target().x, picture.target().zoom_width), (100, 50));
}

#[test]
fn free_transform_boxes_follow_game_exe_anchor_rules() {
    // The box a 64 x 32 picture at (100, 50) starts a 1-tick move from.
    let start_box = |anchor| {
        let mut pictures = Pictures::new();
        pictures.apply(PictureCommand {
            ids: (1, 1),
            delay: 0,
            action: PictureAction::Show {
                source: file("Picture/A.png"),
                change: PictureChange {
                    anchor: Some(anchor),
                    x: Some(100),
                    y: Some(50),
                    ..PictureChange::default()
                },
            },
        });
        pictures.apply_measured(moved(1, free(QUAD, 1)), Some(&FixedMetrics));
        pictures.get(1).unwrap().look.free_transform.unwrap()
    };
    let corners = |(l, t), (r, b)| [(l, t), (r, t), (l, b), (r, b)];
    assert_eq!(start_box(Anchor::TopLeft), corners((100, 50), (164, 82)));
    assert_eq!(start_box(Anchor::BottomLeft), corners((100, 18), (164, 50)));
    assert_eq!(start_box(Anchor::TopRight), corners((36, 50), (100, 82)));
    assert_eq!(start_box(Anchor::BottomRight), corners((36, 18), (100, 50)));
    // The centered-top and -bottom anchors take the top-right branch.
    assert_eq!(start_box(Anchor::TopCenter), corners((36, 50), (100, 82)));
    assert_eq!(
        start_box(Anchor::BottomCenter),
        corners((36, 50), (100, 82))
    );
}

#[test]
fn plain_moves_keep_free_transform_and_plain_shows_end_it() {
    let mut pictures = Pictures::new();
    let show_free = PictureCommand {
        ids: (1, 1),
        delay: 0,
        action: PictureAction::Show {
            source: file("Picture/A.png"),
            change: free(QUAD, 0),
        },
    };
    pictures.apply(show_free);
    pictures.apply(moved(
        1,
        PictureChange {
            x: Some(500),
            opacity: Some(100),
            ..PictureChange::default()
        },
    ));
    // The absolute X moves the corners' middle (20) to 500; Y stays.
    let picture = pictures.get(1).unwrap();
    assert_eq!(
        picture.look.free_transform,
        Some([(480, 0), (520, 0), (480, 30), (520, 30)])
    );
    assert_eq!(picture.look.opacity, 100);
    assert_eq!(info(&pictures, 1, picture_field::X), Some(500));
    assert_eq!(info(&pictures, 1, picture_field::Y), Some(15));
    // A show without corners: the position becomes their middle.
    pictures.apply(PictureCommand {
        ids: (1, 1),
        delay: 0,
        action: PictureAction::Show {
            source: file("Picture/A.png"),
            change: PictureChange::default(),
        },
    });
    let picture = pictures.get(1).unwrap();
    assert_eq!(picture.look.free_transform, None);
    assert_eq!((picture.look.x, picture.look.y), (500, 15));
    assert_eq!(corner_fields(&pictures, 1), [Some(-1); 8]);
}

/// A picture shown free-transformed over `QUAD`, then moved by `change`.
fn plain_moved_free_picture(change: PictureChange) -> Pictures {
    let mut pictures = Pictures::new();
    pictures.apply(PictureCommand {
        ids: (1, 1),
        delay: 0,
        action: PictureAction::Show {
            source: file("Picture/A.png"),
            change: free(QUAD, 0),
        },
    });
    pictures.apply(moved(1, change));
    pictures
}

#[test]
fn a_relative_plain_move_shifts_every_corner() {
    let mut pictures = plain_moved_free_picture(PictureChange {
        x: Some(-12),
        y: Some(7),
        relative: true,
        duration: 4,
        ..PictureChange::default()
    });
    let shifted = [(-12, 7), (28, 7), (-12, 37), (28, 37)];
    assert_eq!(
        pictures.get(1).unwrap().target().free_transform,
        Some(shifted)
    );
    // It eases from where the corners are: one tick of four moves a quarter of the way.
    pictures.tick();
    assert_eq!(
        pictures.get(1).unwrap().look.free_transform,
        Some([(-3, 2), (37, 2), (-3, 32), (37, 32)])
    );
    for _ in 0..3 {
        pictures.tick();
    }
    assert_eq!(pictures.get(1).unwrap().look.free_transform, Some(shifted));
}

#[test]
fn an_absolute_plain_move_puts_the_corners_middle_on_the_position() {
    let pictures = plain_moved_free_picture(PictureChange {
        x: Some(100),
        y: Some(-5),
        ..PictureChange::default()
    });
    // The middle (20, 15) goes to (100, -5): a shift of (80, -20).
    assert_eq!(
        pictures.get(1).unwrap().look.free_transform,
        Some([(80, -20), (120, -20), (80, 10), (120, 10)])
    );
}

#[test]
fn an_absolute_plain_move_keeps_an_axis_it_leaves_unchanged() {
    let pictures = plain_moved_free_picture(PictureChange {
        y: Some(115),
        ..PictureChange::default()
    });
    assert_eq!(
        pictures.get(1).unwrap().look.free_transform,
        Some([(0, 100), (40, 100), (0, 130), (40, 130)])
    );
}

#[test]
fn a_looping_relative_track_keeps_scrolling_its_corners() {
    let mut pictures = plain_moved_free_picture(PictureChange::default());
    for _ in 0..3 {
        pictures.apply(moved(
            1,
            PictureChange {
                x: Some(-10),
                relative: true,
                duration: 2,
                ..PictureChange::default()
            },
        ));
        pictures.tick();
        pictures.tick();
    }
    assert_eq!(
        pictures.get(1).unwrap().look.free_transform,
        Some([(-30, 0), (10, 0), (-30, 30), (10, 30)])
    );
}

#[test]
fn a_plain_move_truncates_the_corners_middle_toward_zero() {
    let mut pictures = Pictures::new();
    pictures.apply(PictureCommand {
        ids: (1, 1),
        delay: 0,
        action: PictureAction::Show {
            source: file("Picture/A.png"),
            change: free([(-3, -3), (0, 0), (0, 0), (0, 0)], 0),
        },
    });
    // The sum -3 over 4 truncates to 0, not -1: the shift is the position itself.
    pictures.apply(moved(
        1,
        PictureChange {
            x: Some(10),
            y: Some(10),
            ..PictureChange::default()
        },
    ));
    assert_eq!(
        pictures.get(1).unwrap().look.free_transform,
        Some([(7, 7), (10, 10), (10, 10), (10, 10)])
    );
}

#[test]
fn text_and_window_pictures_move_instead_of_taking_corners() {
    let mut pictures = Pictures::new();
    let text = crate::text_codes::expand("Hi", |_, _| None);
    pictures.apply(PictureCommand {
        ids: (1, 1),
        delay: 0,
        action: PictureAction::Show {
            source: PictureSource::Text(text),
            change: PictureChange::default(),
        },
    });
    pictures.apply(moved(
        1,
        PictureChange {
            x: Some(12),
            y: Some(34),
            ..free(QUAD, 0)
        },
    ));
    let picture = pictures.get(1).unwrap();
    assert_eq!(picture.look.free_transform, None);
    assert_eq!((picture.look.x, picture.look.y), (12, 34));
}

#[test]
fn restorable_pictures_are_the_settled_state_at_their_targets() {
    let mut pictures = Pictures::new();
    pictures.apply(show(1, 5, 6));
    pictures.apply(show(2, 0, 0));
    pictures.apply(moved(
        2,
        PictureChange {
            x: Some(100),
            duration: 20,
            ..PictureChange::default()
        },
    ));
    pictures.tick();
    assert!(pictures.get(2).unwrap().is_moving());
    // A picture on its way out is going away, so a save leaves it out.
    pictures.apply(show(3, 1, 1));
    pictures.apply(erase((3, 3), 10));
    let restorable = pictures.restorable();
    let summary: Vec<_> = restorable
        .iter()
        .map(|p| (p.id, p.look.x, p.look.y, p.pattern, p.z_order))
        .collect();
    assert_eq!(summary, [(1, 5, 6, 1, 0), (2, 100, 0, 1, 0)]);
    // Putting them back and asking again gives the same list.
    let mut again = Pictures::new();
    again.replace(restorable.clone());
    assert_eq!(again.restorable(), restorable);
}

#[test]
fn replace_makes_the_restored_pictures_the_whole_table() {
    let mut pictures = Pictures::new();
    pictures.apply(show(1, 5, 6));
    pictures.apply(PictureCommand {
        delay: 30,
        ..show(2, 0, 0)
    });
    pictures.replace([RestoredPicture {
        auto_pattern: None,
        shift: Default::default(),
        id: 5000,
        source: file("Picture/COM_Black.png"),
        pattern: 2,
        look: PictureLook {
            x: -3,
            opacity: 128,
            ..PictureLook::default()
        },
        z_order: 4,
        show_order: 10,
        traits: PictureTraits::default(),
    }]);
    assert_eq!(pictures.len(), 1);
    let black = pictures.get(5000).unwrap();
    assert_eq!(black.pattern, 2);
    assert_eq!(
        (black.look.x, black.look.opacity, black.z_order),
        (-3, 128, 4)
    );
    assert!(!black.is_moving());
    // The delayed show of the old table never runs.
    for _ in 0..40 {
        pictures.tick();
    }
    assert_eq!(pictures.len(), 1);
    pictures.replace([]);
    assert!(pictures.is_empty());
}
fn orders(pictures: &Pictures) -> Vec<(i32, i32)> {
    pictures
        .restorable()
        .iter()
        .map(|p| (p.id, p.show_order))
        .collect()
}

#[test]
fn the_show_order_is_the_rank_of_creation_and_the_list_is_by_id() {
    let mut pictures = Pictures::new();
    pictures.apply(show(7, 0, 0));
    pictures.apply(show(3, 0, 0));
    assert_eq!(orders(&pictures), [(3, 1), (7, 0)]);
    // A show over a shown picture keeps its place.
    pictures.apply(show(7, 5, 5));
    assert_eq!(orders(&pictures), [(3, 1), (7, 0)]);
    // The order is among the pictures held: an erased one leaves none,
    // and a new picture is the last.
    pictures.apply(erase((7, 7), 0));
    pictures.apply(show(1, 0, 0));
    assert_eq!(orders(&pictures), [(1, 1), (3, 0)]);
}

#[test]
fn a_loaded_picture_keeps_the_order_its_save_gives() {
    let restored = |id, show_order| RestoredPicture {
        auto_pattern: None,
        shift: Default::default(),
        id,
        source: file("Picture/A.png"),
        pattern: 1,
        look: PictureLook::default(),
        z_order: 0,
        show_order,
        traits: PictureTraits::default(),
    };
    let mut pictures = Pictures::new();
    pictures.replace([restored(3, 1), restored(7, 0)]);
    assert_eq!(orders(&pictures), [(3, 1), (7, 0)]);
    // A picture shown after the load is the last shown.
    pictures.apply(show(1, 0, 0));
    assert_eq!(orders(&pictures), [(1, 2), (3, 1), (7, 0)]);
}

#[test]
fn anchor_offsets_of_extreme_sizes_wrap_instead_of_overflowing() {
    assert_eq!(
        Anchor::BottomRight.top_left_offset(i32::MIN, i32::MIN),
        (i32::MIN, i32::MIN)
    );
    assert_eq!(
        Anchor::BottomRight.mirrored_top_left_offset(i32::MIN, i32::MIN, (true, true)),
        (0, 0)
    );
}

#[test]
fn the_hit_test_of_extreme_corners_does_not_overflow() {
    let corners = [(i32::MIN, i32::MIN), (i32::MAX, i32::MIN), (0, i32::MAX)];
    assert!(in_triangle((0, 0), corners));
}

#[test]
fn a_corner_field_past_the_eighth_reads_as_no_corner() {
    let mut pictures = Pictures::new();
    pictures.apply(show(1, 0, 0));
    let picture = pictures.get(1).expect("shown");
    assert_eq!(picture.corner_field(8), -1);
}

#[test]
fn a_legacy_move_keeps_the_link_to_the_scroll() {
    let mut pictures = Pictures::new();
    pictures.set_legacy_move(true);
    pictures.apply(show_with(1, linked(0, 0)));
    pictures.apply(moved(1, PictureChange::default()));
    assert!(pictures.get(1).unwrap().link_to_scroll);
}

#[test]
fn a_v3_move_still_clears_the_link_to_the_scroll() {
    let mut pictures = Pictures::new();
    pictures.apply(show_with(1, linked(0, 0)));
    pictures.apply(moved(1, PictureChange::default()));
    assert!(!pictures.get(1).unwrap().link_to_scroll);
}

#[test]
fn command_124_reads_a_linked_pictures_position_less_the_camera() {
    // A fog layer that tiles the map reads each cloud's X / Y, adds the camera back (system
    // variables 104 / 105) and compares that with the map size: the read is the screen position,
    // which the stored map position less the scroll gives.
    let mut pictures = Pictures::new();
    pictures.set_camera((100, 10));
    pictures.apply(show_with(1, linked(20, 5)));
    pictures.apply(show(2, 7, 9));
    pictures.set_camera((300, 40));
    let read = |id, field| pictures.info(id, field, None, (0, 0));
    // Stored (120, 15), seen from camera (300, 40).
    assert_eq!(read(1, picture_field::X), Some(-180));
    assert_eq!(read(1, picture_field::Y), Some(-25));
    // An unlinked picture is in screen coordinates already.
    assert_eq!(read(2, picture_field::X), Some(7));
    assert_eq!(read(2, picture_field::Y), Some(9));
    // Not a position: unchanged.
    assert_eq!(read(1, picture_field::OPACITY), Some(255));
    // No picture: the sentinel is not shifted.
    assert_eq!(read(9, picture_field::X), Some(-1));
}

fn reset_delay(first: i32, last: i32) -> PictureCommand {
    PictureCommand {
        ids: (first, last),
        delay: 0,
        action: PictureAction::ResetDelay,
    }
}

fn delayed_opacity(ids: (i32, i32), opacity: i32, delay: u32) -> PictureCommand {
    PictureCommand {
        ids,
        delay,
        action: PictureAction::Move(PictureChange {
            opacity: Some(opacity),
            ..PictureChange::default()
        }),
    }
}

#[test]
fn reset_delay_of_one_picture_keeps_the_pending_range_commands_of_the_others() {
    // A popup: the generic picture effect queues a delayed fade-in
    // of the pictures `1..=3`; the next text picture (3) then resets its own
    // delay before it is shown. Only picture 3 loses its pending command.
    let mut pictures = Pictures::default();
    for id in 1..=3 {
        pictures.apply(show_with(
            id,
            PictureChange {
                opacity: Some(0),
                ..PictureChange::default()
            },
        ));
    }
    pictures.apply(delayed_opacity((1, 3), 255, 5));
    pictures.apply(reset_delay(3, 3));
    for _ in 0..6 {
        pictures.tick();
    }
    assert_eq!(look(&pictures, 1).opacity, 255);
    assert_eq!(look(&pictures, 2).opacity, 255);
    assert_eq!(look(&pictures, 3).opacity, 0);
}

#[test]
fn reset_delay_in_the_middle_of_a_pending_range_splits_it_in_order() {
    let mut pictures = Pictures::default();
    for id in 1..=5 {
        pictures.apply(show_with(id, PictureChange::default()));
    }
    pictures.apply(delayed_opacity((5, 1), 40, 2));
    pictures.apply(delayed_opacity((1, 5), 90, 2));
    pictures.apply(reset_delay(2, 4));
    pictures.tick();
    pictures.tick();
    pictures.tick();
    // Both commands ran for the pictures outside the reset, in queue order.
    assert_eq!(look(&pictures, 1).opacity, 90);
    assert_eq!(look(&pictures, 5).opacity, 90);
    assert_eq!(look(&pictures, 3).opacity, 255);
}

#[test]
fn reset_delay_covering_a_pending_range_cancels_it() {
    let mut pictures = Pictures::default();
    pictures.apply(show_with(1, PictureChange::default()));
    pictures.apply(delayed_opacity((1, 1), 0, 1));
    pictures.apply(reset_delay(0, 9));
    pictures.tick();
    assert_eq!(look(&pictures, 1).opacity, 255);
}

fn effect_cmd(id: i32, effect: PictureEffect) -> PictureCommand {
    PictureCommand {
        ids: (id, id),
        delay: 0,
        action: PictureAction::Effect(effect),
    }
}

fn erase_now(lo: i32, hi: i32) -> PictureCommand {
    PictureCommand {
        ids: (lo, hi),
        delay: 0,
        action: PictureAction::Erase { duration: 0 },
    }
}

fn faded_and_raised(pictures: &mut Pictures) {
    pictures.apply(show(5, 0, 0));
    pictures.tick();
    pictures.apply(effect_cmd(
        5,
        PictureEffect::RelOpacity {
            opacity: -255,
            duration: 0,
        },
    ));
    pictures.apply(effect_cmd(5, PictureEffect::ZOrder(7)));
}

#[test]
fn erased_effects_carry_to_a_show_in_the_same_tick_below_the_version_gate() {
    let mut pictures = Pictures::default();
    pictures.set_keep_erased_effects(true);
    faded_and_raised(&mut pictures);
    pictures.apply(erase_now(0, 3000));
    assert!(pictures.get(5).is_none());
    pictures.apply(show_file(5, "Picture/B.png"));
    let picture = pictures.get(5).expect("shown again");
    assert_eq!(picture.effects.opacity_delta(), -255);
    assert_eq!(picture.z_order, 7);
    assert_eq!(picture.source, file("Picture/B.png"));
}

#[test]
fn erased_effects_are_gone_after_the_tick() {
    let mut pictures = Pictures::default();
    pictures.set_keep_erased_effects(true);
    faded_and_raised(&mut pictures);
    pictures.apply(erase_now(5, 5));
    pictures.tick();
    pictures.apply(show_file(5, "Picture/B.png"));
    let picture = pictures.get(5).expect("shown again");
    assert!(picture.effects.is_idle());
    assert_eq!(picture.z_order, 0);
}

#[test]
fn effects_issued_after_the_erase_reach_the_erased_slot_in_the_same_tick() {
    let mut pictures = Pictures::default();
    pictures.set_keep_erased_effects(true);
    pictures.apply(show(5, 0, 0));
    pictures.tick();
    pictures.apply(erase_now(5, 5));
    pictures.apply(effect_cmd(5, PictureEffect::ZOrder(9)));
    pictures.apply(show_file(5, "Picture/B.png"));
    assert_eq!(pictures.get(5).map(|p| p.z_order), Some(9));
}

#[test]
fn erased_effects_are_reset_at_once_from_the_version_gate() {
    let mut pictures = Pictures::default();
    pictures.set_keep_erased_effects(false);
    faded_and_raised(&mut pictures);
    pictures.apply(erase_now(5, 5));
    pictures.apply(show_file(5, "Picture/B.png"));
    let picture = pictures.get(5).expect("shown again");
    assert!(picture.effects.is_idle());
    assert_eq!(picture.z_order, 0);
}

/// A 64 x 32 picture 1 shown top-left at (`x`, `y`): the box is `x..x + 64`, `y..y + 32`.
fn box_picture(x: i32, y: i32, change: PictureChange) -> Pictures {
    let mut pictures = Pictures::new();
    pictures.apply_measured(
        PictureCommand {
            ids: (1, 1),
            delay: 0,
            action: PictureAction::Show {
                source: file("Picture/A.png"),
                change: PictureChange {
                    x: Some(x),
                    y: Some(y),
                    ..change
                },
            },
        },
        Some(&FixedMetrics),
    );
    pictures
}

fn effect_on_1(pictures: &mut Pictures, effect: PictureEffect) {
    pictures.apply(effect_cmd(1, effect));
}

/// Field 8 of picture 1 through [`Pictures::info`], which carries the camera and the edge rule.
fn hovering(pictures: &Pictures, mouse: (i32, i32)) -> Option<i32> {
    pictures.info(1, picture_field::MOUSE_HOVER, Some(&FixedMetrics), mouse)
}

#[test]
fn hover_follows_a_shift_effect() {
    let mut pictures = box_picture(100, 50, PictureChange::default());
    assert_eq!(hovering(&pictures, (110, 60)), Some(1));
    // A scrolled page: the box is drawn 30 pixels up, y 20..52.
    effect_on_1(
        &mut pictures,
        PictureEffect::Shift {
            x: 0,
            y: -30,
            duration: 0,
        },
    );
    assert_eq!(hovering(&pictures, (110, 25)), Some(1));
    assert_eq!(hovering(&pictures, (110, 51)), Some(1));
    assert_eq!(hovering(&pictures, (110, 60)), Some(0));
    assert_eq!(hovering(&pictures, (110, 19)), Some(0));
}

#[test]
fn hover_follows_a_relative_position_effect() {
    let mut pictures = box_picture(100, 50, PictureChange::default());
    effect_on_1(
        &mut pictures,
        PictureEffect::RelPos {
            x: 20,
            y: 0,
            duration: 0,
        },
    );
    // The box is x 120..184.
    assert_eq!(hovering(&pictures, (110, 60)), Some(0));
    assert_eq!(hovering(&pictures, (170, 60)), Some(1));
}

#[test]
fn hover_follows_a_zoom_effect_about_its_screen_centre() {
    let mut pictures = box_picture(100, 50, PictureChange::default());
    effect_on_1(
        &mut pictures,
        PictureEffect::Zoom {
            x: 0,
            y: 0,
            percent: 200,
            duration: 0,
        },
    );
    // Position (100, 50) spreads to (200, 100) and the box doubles: x 200..328, y 100..164.
    assert_eq!(hovering(&pictures, (110, 60)), Some(0));
    assert_eq!(hovering(&pictures, (200, 100)), Some(1));
    assert_eq!(hovering(&pictures, (327, 163)), Some(1));
    assert_eq!(hovering(&pictures, (328, 163)), Some(0));
    assert_eq!(hovering(&pictures, (199, 100)), Some(0));
}

/// A 960 x 720 picture at (680, 345) by its center, zoomed to 85 % and spread by `percent`
/// about (412, 344) once it has been shifted by `shift`.
fn zoomed_room(percent: i32, shift: i32) -> Pictures {
    let mut pictures = box_picture(
        680,
        345,
        PictureChange {
            zoom_width: Some(85),
            zoom_height: Some(85),
            anchor: Some(Anchor::Center),
            ..PictureChange::default()
        },
    );
    effect_on_1(
        &mut pictures,
        PictureEffect::Zoom {
            x: 412,
            y: 344,
            percent,
            duration: 0,
        },
    );
    effect_on_1(
        &mut pictures,
        PictureEffect::Shift {
            x: shift,
            y: 0,
            duration: 0,
        },
    );
    pictures
}

#[test]
fn a_zoom_effect_spreads_the_four_edges_of_the_unzoomed_box() {
    let pictures = zoomed_room(400, 0);
    let picture = pictures.get(1).unwrap();
    // The box at 85 % is x 272..1088, y 39..651; each edge then spreads to 4 times its distance
    // from (412, 344). Multiplying the zoom percents instead gives the same box here.
    let edges = picture.zoomed_box((960, 720), PictureBox::IntegerOffsets, (0, 0), 1);
    assert_eq!(edges, Some([-148, -876, 3116, 1572]));
    let shifted = zoomed_room(400, 10);
    let edges =
        shifted
            .get(1)
            .unwrap()
            .zoomed_box((960, 720), PictureBox::IntegerOffsets, (0, 0), 1);
    assert_eq!(
        edges,
        Some([-138, -876, 3126, 1572]),
        "the shift is not spread"
    );
}

#[test]
fn a_zoom_effect_keeps_the_fraction_of_a_percent() {
    // 85 % spread by 350 % is 297.5 %, not the 297 % of multiplied whole percents.
    let pictures = zoomed_room(350, 0);
    let picture = pictures.get(1).unwrap();
    let edges = picture.zoomed_box((960, 720), PictureBox::IntegerOffsets, (0, 0), 1);
    assert_eq!(edges, Some([-78, -723, 2778, 1418]));
}

#[test]
fn a_zoom_effect_spreads_in_whole_pixels_before_version_three() {
    let pictures = zoomed_room(90, 0);
    let picture = pictures.get(1).unwrap();
    // Single precision cuts the spread edge; whole pixels cut the amount added to it.
    let edges = picture.zoomed_box((960, 720), PictureBox::IntegerOffsets, (0, 0), 1);
    assert_eq!(edges, Some([286, 69, 1020, 620]));
    let edges = picture.zoomed_box((960, 720), PictureBox::FloatFloor, (0, 0), 1);
    assert_eq!(edges, Some([286, 69, 1021, 621]));
}

/// A 50 x 50 picture at (100, 100) mirrored at -85 %, its box spread 200 % about the origin.
fn mirrored_box(anchor: Anchor, picture_box: PictureBox) -> Option<[i32; 4]> {
    let mut pictures = box_picture(
        100,
        100,
        PictureChange {
            zoom_width: Some(-85),
            zoom_height: Some(-85),
            anchor: Some(anchor),
            ..PictureChange::default()
        },
    );
    effect_on_1(
        &mut pictures,
        PictureEffect::Zoom {
            x: 0,
            y: 0,
            percent: 200,
            duration: 0,
        },
    );
    pictures
        .get(1)
        .unwrap()
        .zoomed_box((50, 50), picture_box, (0, 0), 1)
}

#[test]
fn a_mirrored_zoom_keeps_the_signed_fraction_on_both_edges_of_every_anchor() {
    // The signed size is -42.5 and its half -21.25; the near edge moves by the whole-pixel
    // signed share (-21 and -42 here) and the far edge lies a whole signed size past it. Before
    // spreading by 200 % about the origin the boxes are x 100 -> 57.5, 121 -> 78.5 and
    // 142 -> 99.5 (likewise in y).
    let at = |anchor| mirrored_box(anchor, PictureBox::IntegerOffsets);
    assert_eq!(at(Anchor::TopLeft), Some([200, 200, 115, 115]));
    assert_eq!(at(Anchor::Center), Some([242, 242, 157, 157]));
    assert_eq!(at(Anchor::BottomLeft), Some([200, 284, 115, 199]));
    assert_eq!(at(Anchor::TopRight), Some([284, 200, 199, 115]));
    assert_eq!(at(Anchor::BottomRight), Some([284, 284, 199, 199]));
    assert_eq!(at(Anchor::TopCenter), Some([242, 200, 157, 115]));
    assert_eq!(at(Anchor::BottomCenter), Some([242, 284, 157, 199]));
}

#[test]
fn an_unzoomed_whole_percent_picture_keeps_its_plain_box() {
    let pictures = box_picture(100, 50, PictureChange::default());
    let picture = pictures.get(1).unwrap();
    assert_eq!(
        picture.zoomed_box((100, 50), PictureBox::IntegerOffsets, (0, 0), 1),
        None
    );
}

#[test]
fn a_zoom_spreads_the_position_before_the_shift_is_added() {
    let mut pictures = box_picture(100, 50, PictureChange::default());
    effect_on_1(
        &mut pictures,
        PictureEffect::Zoom {
            x: 0,
            y: 0,
            percent: 200,
            duration: 0,
        },
    );
    effect_on_1(
        &mut pictures,
        PictureEffect::Shift {
            x: 0,
            y: 40,
            duration: 0,
        },
    );
    let picture = pictures.get(1).unwrap();
    // (100, 50) spreads to (200, 100); the shift of 40 is not doubled to 80.
    assert_eq!(picture.to_screen((100, 50), (0, 0)), (200, 140));
    // The box doubles: x 200..328, y 140..204.
    assert_eq!(hovering(&pictures, (200, 140)), Some(1));
    assert_eq!(hovering(&pictures, (327, 203)), Some(1));
    assert_eq!(hovering(&pictures, (200, 139)), Some(0));
    assert_eq!(hovering(&pictures, (200, 204)), Some(0));
}

#[test]
fn hover_of_a_picture_linked_to_the_scroll_follows_the_camera() {
    let mut pictures = Pictures::new();
    pictures.set_camera((0, 0));
    pictures.apply_measured(show_linked_box(100, 50), Some(&FixedMetrics));
    assert_eq!(hovering(&pictures, (110, 60)), Some(1));
    // The map scrolls by (30, 10): the box is drawn at x 70..134, y 40..72.
    pictures.set_camera((30, 10));
    assert_eq!(hovering(&pictures, (80, 45)), Some(1));
    assert_eq!(hovering(&pictures, (140, 45)), Some(0));
    assert_eq!(hovering(&pictures, (110, 75)), Some(0));
}

fn show_linked_box(x: i32, y: i32) -> PictureCommand {
    PictureCommand {
        ids: (1, 1),
        delay: 0,
        action: PictureAction::Show {
            source: file("Picture/A.png"),
            change: PictureChange {
                x: Some(x),
                y: Some(y),
                link_to_scroll: true,
                ..PictureChange::default()
            },
        },
    }
}

#[test]
fn hover_normalizes_the_box_of_a_negative_zoom() {
    let mirrored = |zoom_width, zoom_height| {
        box_picture(
            100,
            50,
            PictureChange {
                zoom_width: Some(zoom_width),
                zoom_height: Some(zoom_height),
                ..PictureChange::default()
            },
        )
    };
    // Both axes mirrored about the top-left anchor: x 36..100, y 18..50.
    let both = mirrored(-100, -100);
    assert_eq!(hovering(&both, (36, 18)), Some(1));
    assert_eq!(hovering(&both, (99, 49)), Some(1));
    assert_eq!(hovering(&both, (100, 49)), Some(0));
    assert_eq!(hovering(&both, (99, 50)), Some(0));
    assert_eq!(hovering(&both, (35, 18)), Some(0));
    assert_eq!(hovering(&both, (110, 60)), Some(0));
    // Width only: x 36..100, y 50..82.
    let wide = mirrored(-100, 100);
    assert_eq!(hovering(&wide, (50, 60)), Some(1));
    assert_eq!(hovering(&wide, (110, 60)), Some(0));
    // Height only: x 100..164, y 18..50.
    let tall = mirrored(100, -100);
    assert_eq!(hovering(&tall, (110, 20)), Some(1));
    assert_eq!(hovering(&tall, (110, 60)), Some(0));
}

#[test]
fn hover_edges_are_inclusive_below_version_364_and_exclusive_from_it() {
    let mut pictures = box_picture(100, 50, PictureChange::default());
    // The box is x 100..164, y 50..82.
    pictures.set_hover_includes_far_edges(false);
    assert_eq!(hovering(&pictures, (100, 50)), Some(1));
    assert_eq!(hovering(&pictures, (163, 81)), Some(1));
    assert_eq!(hovering(&pictures, (164, 81)), Some(0));
    assert_eq!(hovering(&pictures, (163, 82)), Some(0));
    pictures.set_hover_includes_far_edges(true);
    assert_eq!(hovering(&pictures, (100, 50)), Some(1));
    assert_eq!(hovering(&pictures, (164, 82)), Some(1));
    assert_eq!(hovering(&pictures, (165, 82)), Some(0));
    assert_eq!(hovering(&pictures, (164, 83)), Some(0));
    assert_eq!(hovering(&pictures, (99, 50)), Some(0));
    assert_eq!(hovering(&pictures, (100, 49)), Some(0));
}

#[test]
fn hover_follows_a_free_transform_as_drawn() {
    let mut pictures = box_picture(0, 0, PictureChange::default());
    pictures.apply_measured(
        moved(1, free([(0, 0), (40, 0), (0, 30), (40, 30)], 0)),
        Some(&FixedMetrics),
    );
    effect_on_1(
        &mut pictures,
        PictureEffect::Shift {
            x: 100,
            y: 0,
            duration: 0,
        },
    );
    assert_eq!(hovering(&pictures, (120, 15)), Some(1));
    assert_eq!(hovering(&pictures, (20, 15)), Some(0));
}

/// `pictures.info` of `field` for picture `id`, with no host and the mouse at the origin.
fn queue_info(pictures: &Pictures, id: i32, field: i32) -> Option<i32> {
    pictures.info(id, field, None, (0, 0))
}

fn shown_with(change: PictureChange) -> Pictures {
    let mut pictures = Pictures::new();
    pictures.apply(show_with(1, change));
    pictures
}

#[test]
fn info_origin_is_ten_times_column_plus_row() {
    for (anchor, code) in [
        (Anchor::TopLeft, 0),
        (Anchor::Center, 11),
        (Anchor::BottomLeft, 2),
        (Anchor::TopRight, 20),
        (Anchor::BottomRight, 22),
        (Anchor::TopCenter, 10),
        (Anchor::BottomCenter, 12),
    ] {
        let pictures = shown_with(PictureChange {
            anchor: Some(anchor),
            ..PictureChange::default()
        });
        assert_eq!(info(&pictures, 1, picture_field::ORIGIN), Some(code));
    }
    assert_eq!(info(&Pictures::new(), 1, picture_field::ORIGIN), Some(-1));
}

#[test]
fn info_divisions_read_the_grid_and_one_for_a_window() {
    let pictures = shown_with(PictureChange {
        divisions: Some((4, 3)),
        ..PictureChange::default()
    });
    assert_eq!(info(&pictures, 1, picture_field::DIVISIONS_X), Some(4));
    assert_eq!(info(&pictures, 1, picture_field::DIVISIONS_Y), Some(3));
    // Never divided: one cell.
    let plain = shown_with(PictureChange::default());
    assert_eq!(info(&plain, 1, picture_field::DIVISIONS_X), Some(1));
    assert_eq!(info(&plain, 1, picture_field::DIVISIONS_Y), Some(1));
    // A window picture reads 1 whatever its size.
    let mut window = Pictures::new();
    window.apply(PictureCommand {
        ids: (1, 1),
        delay: 0,
        action: PictureAction::Show {
            source: PictureSource::Window {
                file: "SystemFile/WindowBase.png".to_owned(),
                width: 120,
                height: 80,
            },
            change: PictureChange::default(),
        },
    });
    assert_eq!(info(&window, 1, picture_field::DIVISIONS_X), Some(1));
    assert_eq!(info(&window, 1, picture_field::DIVISIONS_Y), Some(1));
    assert_eq!(
        info(&Pictures::new(), 1, picture_field::DIVISIONS_X),
        Some(-1)
    );
    assert_eq!(
        info(&Pictures::new(), 1, picture_field::DIVISIONS_Y),
        Some(-1)
    );
}

#[test]
fn info_blend_and_scroll_link_read_the_picture() {
    for (blend, code) in [
        (BlendMode::Normal, 0),
        (BlendMode::Add, 1),
        (BlendMode::Subtract, 2),
        (BlendMode::Multiply, 3),
    ] {
        let pictures = shown_with(PictureChange {
            blend: Some(blend),
            ..PictureChange::default()
        });
        assert_eq!(info(&pictures, 1, picture_field::BLEND_MODE), Some(code));
        assert_eq!(info(&pictures, 1, picture_field::SCROLL_LINK), Some(0));
    }
    let pictures = shown_with(linked(0, 0));
    assert_eq!(info(&pictures, 1, picture_field::SCROLL_LINK), Some(1));
    assert_eq!(
        info(&Pictures::new(), 1, picture_field::BLEND_MODE),
        Some(-1)
    );
    assert_eq!(
        info(&Pictures::new(), 1, picture_field::SCROLL_LINK),
        Some(-1)
    );
}

#[test]
fn info_duration_outlives_the_transition_and_remaining_counts_down() {
    let mut pictures = shown_with(PictureChange {
        duration: 10,
        ..PictureChange::default()
    });
    assert_eq!(info(&pictures, 1, picture_field::DURATION), Some(10));
    assert_eq!(
        info(&pictures, 1, picture_field::REMAINING_FRAMES),
        Some(10)
    );
    for _ in 0..4 {
        pictures.tick();
    }
    assert_eq!(info(&pictures, 1, picture_field::DURATION), Some(10));
    assert_eq!(info(&pictures, 1, picture_field::REMAINING_FRAMES), Some(6));
    for _ in 0..6 {
        pictures.tick();
    }
    // Finished: the duration stays, nothing remains.
    assert!(!pictures.get(1).unwrap().is_moving());
    assert_eq!(info(&pictures, 1, picture_field::DURATION), Some(10));
    assert_eq!(info(&pictures, 1, picture_field::REMAINING_FRAMES), Some(0));
    // A move of 0 frames resets the duration.
    pictures.apply(moved(1, PictureChange::default()));
    assert_eq!(info(&pictures, 1, picture_field::DURATION), Some(0));
    assert_eq!(info(&Pictures::new(), 1, picture_field::DURATION), Some(-1));
    assert_eq!(
        info(&Pictures::new(), 1, picture_field::REMAINING_FRAMES),
        Some(-1)
    );
}

fn delayed_move(ids: (i32, i32), delay: u32) -> PictureCommand {
    PictureCommand {
        ids,
        delay,
        action: PictureAction::Move(PictureChange::default()),
    }
}

#[test]
fn info_delays_read_the_pending_commands_that_name_the_picture() {
    let mut pictures = shown_with(PictureChange::default());
    pictures.apply(show(2, 0, 0));
    // Nothing queued: -1.
    assert_eq!(queue_info(&pictures, 1, picture_field::MIN_DELAY), Some(-1));
    assert_eq!(queue_info(&pictures, 1, picture_field::MAX_DELAY), Some(-1));
    pictures.apply(delayed_move((1, 1), 30));
    pictures.apply(delayed_move((1, 3), 12));
    pictures.apply(delayed_move((2, 2), 99));
    assert_eq!(queue_info(&pictures, 1, picture_field::MIN_DELAY), Some(12));
    assert_eq!(queue_info(&pictures, 1, picture_field::MAX_DELAY), Some(30));
    assert_eq!(queue_info(&pictures, 2, picture_field::MIN_DELAY), Some(12));
    assert_eq!(queue_info(&pictures, 2, picture_field::MAX_DELAY), Some(99));
    // The delays count down with the ticks.
    pictures.tick();
    assert_eq!(queue_info(&pictures, 1, picture_field::MIN_DELAY), Some(11));
    assert_eq!(queue_info(&pictures, 1, picture_field::MAX_DELAY), Some(29));
    // A missing picture reads -1 whatever is queued for its ID.
    pictures.apply(delayed_move((7, 7), 5));
    assert_eq!(queue_info(&pictures, 7, picture_field::MIN_DELAY), Some(-1));
    // Without the queue, the picture alone answers -1.
    assert_eq!(
        info(&pictures, 1, picture_field::MIN_DELAY),
        Some(-1),
        "a lone picture has no queue"
    );
    assert_eq!(info(&pictures, 1, picture_field::MAX_DELAY), Some(-1));
}

fn delayed_show(id: i32, delay: u32) -> PictureCommand {
    PictureCommand {
        delay,
        ..show(id, 0, 0)
    }
}

fn effect_on(ids: (i32, i32), effect: PictureEffect) -> PictureCommand {
    PictureCommand {
        ids,
        delay: 0,
        action: PictureAction::Effect(effect),
    }
}

const SHIFT_7_3: PictureEffect = PictureEffect::Shift {
    x: 7,
    y: 3,
    duration: 0,
};

#[test]
fn effects_given_while_a_show_waits_its_delay_reach_the_new_picture() {
    let mut pictures = Pictures::new();
    pictures.apply(delayed_show(5, 2));
    pictures.apply(effect_on((1, 9), SHIFT_7_3));
    pictures.apply(effect_on((5, 5), PictureEffect::ZOrder(4)));
    assert!(pictures.get(5).is_none());
    pictures.tick();
    pictures.tick();
    assert!(pictures.get(5).is_none());
    pictures.tick();
    let picture = pictures.get(5).expect("the delayed show ran");
    assert_eq!(picture.effects.offset(), (7, 3));
    assert_eq!(picture.z_order, 4);
    // The wait is over: later effects reach the shown picture only.
    pictures.apply(effect_on((5, 5), PictureEffect::ZOrder(8)));
    assert_eq!(pictures.get(5).unwrap().z_order, 8);
}

#[test]
fn a_delayed_show_after_a_zero_frame_erase_inherits_then_takes_the_shift() {
    let mut pictures = Pictures::new();
    pictures.set_keep_erased_effects(true);
    pictures.apply(show(5, 0, 0));
    pictures.apply(effect_on((5, 5), PictureEffect::ZOrder(2)));
    pictures.apply(erase((5, 5), 0));
    pictures.apply(delayed_show(5, 1));
    pictures.apply(effect_on((5, 5), SHIFT_7_3));
    pictures.tick();
    pictures.tick();
    pictures.tick();
    let picture = pictures.get(5).expect("the delayed show ran");
    assert_eq!(picture.z_order, 2);
    assert_eq!(picture.effects.offset(), (7, 3));
}

#[test]
fn reset_delay_drops_the_effects_waiting_for_a_cancelled_show() {
    let mut pictures = Pictures::new();
    pictures.apply(delayed_show(5, 3));
    pictures.apply(delayed_show(6, 3));
    pictures.apply(effect_on((5, 6), SHIFT_7_3));
    pictures.apply(PictureCommand {
        ids: (5, 5),
        delay: 0,
        action: PictureAction::ResetDelay,
    });
    // Showing 5 again without a queued show starts from a fresh slot.
    pictures.apply(show(5, 0, 0));
    assert!(pictures.get(5).unwrap().effects.is_idle());
    for _ in 0..4 {
        pictures.tick();
    }
    assert_eq!(pictures.get(6).unwrap().effects.offset(), (7, 3));
}

#[test]
fn a_picture_waiting_for_its_delayed_show_is_in_use() {
    let mut pictures = Pictures::new();
    let in_use = |pictures: &Pictures, id| pictures.info(id, picture_field::IN_USE, None, (0, 0));
    // A message window's pause cursor: each frame, while the ID is not in use, drop what waits
    // for it and show it again a few frames later.
    let mut shows = 0;
    for _ in 0..10 {
        if in_use(&pictures, 5) != Some(1) {
            pictures.apply(reset_delay(5, 5));
            pictures.apply(delayed_show(5, 5));
            shows += 1;
        }
        pictures.tick();
    }
    assert_eq!(shows, 1);
    assert!(pictures.get(5).is_some(), "the show was never cancelled");
    // A reset that cancels the waiting show frees the ID.
    pictures.apply(delayed_show(6, 5));
    pictures.apply(reset_delay(6, 6));
    assert_eq!(in_use(&pictures, 6), Some(0));
}

fn show_text(id: i32, raw: &str) -> PictureCommand {
    PictureCommand {
        ids: (id, id),
        delay: 0,
        action: PictureAction::Show {
            source: PictureSource::Text(crate::text_codes::expand(raw, |_, _| None)),
            change: PictureChange::default(),
        },
    }
}

/// A typewriter at `speed` characters a second, 60 frames a second.
fn typing_at(speed: i32) -> crate::message::Typewriter {
    crate::message::Typewriter {
        speed,
        ..crate::message::Typewriter::default()
    }
}

fn typed_chars(pictures: &Pictures, id: i32) -> Option<usize> {
    pictures.get(id)?.text_reveal().map(|reveal| reveal.chars)
}

#[test]
fn a_text_picture_types_at_the_speed_it_was_shown_with() {
    let mut pictures = Pictures::default();
    // 30 characters a second is one byte per frame.
    pictures.set_text_typewriter(typing_at(30));
    pictures.apply(show_text(1, "ABC"));
    assert_eq!(typed_chars(&pictures, 1), Some(0));
    assert_eq!(info(&pictures, 1, picture_field::STRING_DONE), Some(0));
    pictures.tick();
    assert_eq!(typed_chars(&pictures, 1), Some(1));
    // The speed was captured at the show: a later change leaves it typing.
    pictures.set_text_typewriter(typing_at(999_999));
    pictures.tick();
    assert_eq!(typed_chars(&pictures, 1), Some(2));
    assert_eq!(info(&pictures, 1, picture_field::STRING_DONE), Some(0));
    pictures.tick();
    assert_eq!(typed_chars(&pictures, 1), Some(3));
    assert_eq!(info(&pictures, 1, picture_field::STRING_DONE), Some(1));
    // A picture shown at the boot speed is all there at once, but reads done only from the
    // first tick after its show.
    pictures.set_text_typewriter(typing_at(1_000_000));
    pictures.apply(show_text(2, "ABC"));
    assert_eq!(typed_chars(&pictures, 2), None);
    assert_eq!(info(&pictures, 2, picture_field::STRING_DONE), Some(0));
    pictures.tick();
    assert_eq!(info(&pictures, 2, picture_field::STRING_DONE), Some(1));
}

#[test]
fn picture_text_with_inline_speed_keeps_typewriter_at_default_instant_speed() {
    let mut pictures = Pictures::default();
    pictures.set_text_typewriter(typing_at(1_000_000));
    pictures.apply(show_text(1, "\\sp[30]Hello"));
    assert_eq!(typed_chars(&pictures, 1), Some(0));
    for typed in 1..5 {
        pictures.tick();
        assert_eq!(typed_chars(&pictures, 1), Some(typed));
        assert_eq!(info(&pictures, 1, picture_field::STRING_DONE), Some(0));
    }
    pictures.tick();
    assert_eq!(typed_chars(&pictures, 1), Some(5));
    assert_eq!(info(&pictures, 1, picture_field::STRING_DONE), Some(1));
}

#[test]
fn an_instant_text_picture_reads_not_done_on_the_frame_of_its_show() {
    let mut pictures = Pictures::default();
    // The boot speed (system variable 11 at 1,000,000): no typewriter at all.
    pictures.apply(show_text(1, "ABC"));
    assert_eq!(info(&pictures, 1, picture_field::STRING_DONE), Some(0));
    pictures.tick();
    assert_eq!(info(&pictures, 1, picture_field::STRING_DONE), Some(1));
    // A show over the shown picture starts again from 0.
    pictures.apply(show_text(1, "DEF"));
    assert_eq!(info(&pictures, 1, picture_field::STRING_DONE), Some(0));
    pictures.tick();
    assert_eq!(info(&pictures, 1, picture_field::STRING_DONE), Some(1));
}

#[test]
fn a_descending_erase_range_erases_the_whole_inclusive_range() {
    let erase = |ids, duration| PictureCommand {
        ids,
        delay: 0,
        action: PictureAction::Erase { duration },
    };
    let shown_ids = |pictures: &Pictures| pictures.iter().map(|(id, _)| id).collect::<Vec<i32>>();
    // Game.exe (v2.29, v3.05, v3.691) orders the range low first before the erase loop.
    for (start, end) in [(2, -6), (80_005, 80_000)] {
        let (lo, hi) = (start.min(end), start.max(end));
        let inside = [lo, lo + 1, hi - 1, hi];
        let outside = [lo - 1, hi + 1];
        let mut all: Vec<i32> = inside.iter().chain(&outside).copied().collect();
        all.sort_unstable();

        // At once.
        let mut pictures = Pictures::default();
        for &id in &all {
            pictures.apply(show_text(id, "A"));
        }
        pictures.apply(erase((start, end), 0));
        assert_eq!(shown_ids(&pictures), outside, "0 frames, ({start}, {end})");

        // Fading out.
        let mut pictures = Pictures::default();
        for &id in &all {
            pictures.apply(show_text(id, "A"));
        }
        pictures.apply(erase((start, end), 10));
        pictures.tick();
        for id in inside {
            let remaining = info(&pictures, id, picture_field::REMAINING_FRAMES);
            assert!(
                remaining.is_some_and(|frames| frames > 0),
                "picture {id} fades for ({start}, {end}): {remaining:?}"
            );
        }
        for id in outside {
            assert_eq!(
                info(&pictures, id, picture_field::REMAINING_FRAMES),
                Some(0),
                "picture {id} lies outside ({start}, {end})"
            );
        }
        for _ in 0..10 {
            pictures.tick();
        }
        assert_eq!(shown_ids(&pictures), outside, "faded out, ({start}, {end})");
    }
}

#[test]
fn an_older_era_reads_minus_one_past_its_last_picture_field() {
    use picture_field::{MAX_DELAY, ORIGIN, VIDEO_DURATION, Z_ORDER};
    let mut pictures = Pictures::default();
    pictures.apply(show_text(1, "A"));
    let read = |pictures: &Pictures, field| pictures.info(1, field, Some(&FixedMetrics), (0, 0));
    // The latest era answers up to 35.
    assert_eq!(read(&pictures, MAX_DELAY), Some(-1));
    assert_eq!(read(&pictures, Z_ORDER), Some(0));
    // Below 3.50: up to 24.
    pictures.set_info_max_field(crate::compat::CompatProfile::v330().picture_info_max_field);
    let origin = pictures.get(1).map(|p| p.anchor.origin_code());
    assert_eq!(read(&pictures, ORIGIN), origin);
    assert_eq!(read(&pictures, 25), Some(-1));
    // Below 3.00: up to 22.
    pictures.set_info_max_field(22);
    assert_eq!(read(&pictures, VIDEO_DURATION), Some(0));
    assert_eq!(read(&pictures, Z_ORDER), Some(-1));
    // Below 2.26: up to 20.
    pictures.set_info_max_field(crate::compat::CompatProfile::v224().picture_info_max_field);
    assert_eq!(read(&pictures, 20), Some(-1), "no free transform");
    assert_eq!(read(&pictures, VIDEO_DURATION), Some(-1));
    assert_eq!(read(&pictures, picture_field::IN_USE), Some(1));
    // Past 35 stays unanswered in every era.
    assert_eq!(read(&pictures, 36), None);
    // The latest again.
    pictures.set_info_max_field(35);
    assert_eq!(read(&pictures, Z_ORDER), Some(0));
}

#[test]
fn a_delayed_text_picture_takes_the_speed_when_its_delay_ends() {
    let mut pictures = Pictures::default();
    pictures.set_text_typewriter(typing_at(30));
    let mut delayed = show_text(1, "ABC");
    delayed.delay = 1;
    pictures.apply(delayed);
    pictures.set_text_typewriter(typing_at(60));
    pictures.tick();
    assert!(pictures.get(1).is_none(), "still waiting");
    pictures.tick();
    // Shown at the tick the delay ended, and typed from its first frame.
    assert_eq!(typed_chars(&pictures, 1), Some(2));
}

#[test]
fn a_text_picture_pauses_for_its_dot_and_types_instantly_after_a_forward_code() {
    let mut pictures = Pictures::default();
    pictures.set_text_typewriter(typing_at(30));
    pictures.apply(show_text(1, "A\\.BC"));
    pictures.tick();
    assert_eq!(typed_chars(&pictures, 1), Some(1));
    // `\.` waits 16 frames before the rest types.
    for _ in 0..16 {
        pictures.tick();
        assert_eq!(typed_chars(&pictures, 1), Some(1));
    }
    pictures.tick();
    assert_eq!(typed_chars(&pictures, 1), Some(2));
    pictures.apply(show_text(2, "\\>ABC"));
    pictures.tick();
    assert_eq!(typed_chars(&pictures, 2), Some(3));
    assert_eq!(info(&pictures, 2, picture_field::STRING_DONE), Some(1));
}

/// `pictures.info` of `field` of picture 1 from a camera, as command 124 reads it.
fn read_from(pictures: &mut Pictures, camera: (i32, i32), field: i32) -> Option<i32> {
    pictures.set_camera(camera);
    pictures.info(1, field, None, (0, 0))
}

#[test]
fn command_124_takes_the_camera_off_a_linked_free_transform_picture() {
    let mut pictures = Pictures::new();
    pictures.apply(show_with(
        1,
        PictureChange {
            free_transform: Some(QUAD),
            link_to_scroll: true,
            ..PictureChange::default()
        },
    ));
    // The stored corners are the same whatever the camera: only the read moves with it.
    let at_origin = (0..=31)
        .map(|field| read_from(&mut pictures, (0, 0), field))
        .collect::<Vec<_>>();
    let from = (30, 7);
    for field in [
        picture_field::X,
        picture_field::Y,
        13,
        14,
        15,
        16,
        17,
        18,
        19,
        20,
    ] {
        // X and the corner fields 13, 15, ... are columns, Y and 14, 16, ... rows.
        let camera = if field == picture_field::X || (field >= 13 && field % 2 == 1) {
            from.0
        } else {
            from.1
        };
        let index = usize::try_from(field).unwrap();
        assert_eq!(
            read_from(&mut pictures, from, field),
            at_origin[index].map(|value| value - camera),
            "field {field}"
        );
    }
    // The fields that are not a position stay as they are.
    for field in [
        picture_field::OPACITY,
        picture_field::PATTERN,
        picture_field::SCROLL_LINK,
    ] {
        let index = usize::try_from(field).unwrap();
        assert_eq!(read_from(&mut pictures, from, field), at_origin[index]);
    }
}

#[test]
fn command_124_leaves_an_unlinked_free_transform_picture_unsubtracted() {
    let mut pictures = Pictures::new();
    pictures.apply(show_with(1, free(QUAD, 0)));
    for field in [picture_field::X, picture_field::Y, 13, 14, 19, 20] {
        let here = read_from(&mut pictures, (0, 0), field);
        assert_eq!(
            read_from(&mut pictures, (30, 7), field),
            here,
            "field {field}"
        );
    }
    // The middle of the corners, and the corners as stored.
    assert_eq!(
        read_from(&mut pictures, (30, 7), picture_field::X),
        Some(20)
    );
    assert_eq!(
        read_from(&mut pictures, (30, 7), picture_field::Y),
        Some(15)
    );
    assert_eq!(read_from(&mut pictures, (30, 7), 19), Some(40));
}

#[test]
fn command_124_keeps_the_missing_corners_of_a_linked_picture_at_minus_one() {
    let mut pictures = Pictures::new();
    pictures.apply(show_with(1, linked(20, 5)));
    for field in 13..=20 {
        assert_eq!(
            read_from(&mut pictures, (30, 7), field),
            Some(-1),
            "field {field}"
        );
    }
    // The position is still the screen one.
    assert_eq!(read_from(&mut pictures, (0, 0), picture_field::X), Some(20));
    assert_eq!(
        read_from(&mut pictures, (30, 7), picture_field::X),
        Some(-10)
    );
}

#[test]
fn picture_info_with_takes_the_view_camera_off_a_linked_picture_once() {
    let pictures = shown_with(linked(20, 5));
    let picture = pictures.get(1);
    let view = HoverView {
        camera: (6, 2),
        picture_box: PictureBox::default(),
        inclusive_far_edges: false,
    };
    let with = |field, view| picture_info_with(1, picture, field, None, (0, 0), view);
    assert_eq!(with(picture_field::X, view), Some(14));
    assert_eq!(with(picture_field::Y, view), Some(3));
    // The plain read has no camera, and the queue's read applies the view's once.
    assert_eq!(
        picture_info(1, picture, picture_field::X, None, (0, 0)),
        Some(20)
    );
    let mut queue = pictures.clone();
    queue.set_camera((6, 2));
    assert_eq!(queue.info(1, picture_field::X, None, (0, 0)), Some(14));
    // An unlinked picture is not shifted by the view.
    let free_standing = shown_with(PictureChange {
        x: Some(20),
        y: Some(5),
        ..PictureChange::default()
    });
    assert_eq!(
        picture_info_with(
            1,
            free_standing.get(1),
            picture_field::X,
            None,
            (0, 0),
            view
        ),
        Some(20)
    );
}

fn show_from(id: i32, source: PictureSource) -> PictureCommand {
    PictureCommand {
        ids: (id, id),
        delay: 0,
        action: PictureAction::Show {
            source,
            change: PictureChange::default(),
        },
    }
}

fn nearest(pictures: &Pictures, id: i32) -> bool {
    pictures.get(id).unwrap().nearest_scaling
}

#[test]
fn a_picture_shown_while_next_picture_nearest_is_set_keeps_the_scaling_it_was_shown_with() {
    let window = PictureSource::Window {
        file: "SystemFile/WindowBase.png".to_owned(),
        width: 40,
        height: 30,
    };
    let mut pictures = Pictures::new();
    pictures.apply(show(1, 0, 0));
    assert!(!nearest(&pictures, 1), "off at boot");
    pictures.set_next_picture_nearest(true);
    pictures.apply(show(2, 0, 0));
    pictures.apply(show_from(3, window));
    pictures.apply(show_text(4, "ABC"));
    for id in [2, 3, 4] {
        assert!(nearest(&pictures, id), "picture {id}");
    }
    // The variable changing later does not touch what is shown, a move keeps it, and a
    // picture shown after it takes the new value.
    pictures.set_next_picture_nearest(false);
    pictures.apply(moved(2, PictureChange::default()));
    pictures.apply(show(5, 0, 0));
    assert_eq!(
        [1, 2, 3, 4, 5].map(|id| nearest(&pictures, id)),
        [false, true, true, true, false]
    );
}

/// Picture 300 shown linked at screen `(30, 40)` under the camera `(100, 200)`, then erased in 0
/// frames; `retain` is the era that keeps the slot's state for command 124.
fn erased_slot(retain: bool) -> Pictures {
    let mut pictures = Pictures::new();
    pictures.set_keep_erased_slots(retain);
    pictures.set_camera((100, 200));
    pictures.apply(show_with(300, linked(30, 40)));
    pictures.tick();
    pictures.apply(erase_now(300, 300));
    pictures
}

#[test]
fn an_erased_slot_reads_its_last_state_below_the_version_gate() {
    use picture_field::{IN_USE, MOUSE_HOVER, OPACITY, X, Y};
    let pictures = erased_slot(true);
    assert!(pictures.get(300).is_none());
    assert_eq!(pictures.len(), 0);
    assert_eq!(pictures.iter().count(), 0);
    assert!(pictures.restorable().is_empty());
    let read = |field| pictures.info(300, field, None, (0, 0));
    // Linked to the scroll: stored (130, 240), read less the camera.
    assert_eq!(read(X), Some(30));
    assert_eq!(read(Y), Some(40));
    assert_eq!(read(OPACITY), Some(255));
    assert_eq!(read(IN_USE), Some(0));
    assert_eq!(read(MOUSE_HOVER), Some(0));
    // A slot never erased is still -1.
    assert_eq!(pictures.info(301, X, None, (0, 0)), Some(-1));
}

#[test]
fn an_erased_slot_reads_minus_one_from_the_version_gate() {
    use picture_field::{IN_USE, MOUSE_HOVER, X, Y};
    let pictures = erased_slot(false);
    let read = |field| pictures.info(300, field, None, (0, 0));
    assert_eq!(read(X), Some(-1));
    assert_eq!(read(Y), Some(-1));
    assert_eq!(read(IN_USE), Some(0));
    assert_eq!(read(MOUSE_HOVER), Some(-1));
}

#[test]
fn a_retained_erased_slot_is_frozen_and_a_show_takes_it_over() {
    use picture_field::{IN_USE, X};
    let mut pictures = erased_slot(true);
    // Neither a move, an effect nor another erase reach it.
    pictures.apply(moved(
        300,
        PictureChange {
            x: Some(500),
            duration: 0,
            ..PictureChange::default()
        },
    ));
    pictures.apply(effect_cmd(300, PictureEffect::ZOrder(9)));
    pictures.apply(erase((300, 300), 0));
    assert_eq!(pictures.info(300, X, None, (0, 0)), Some(30));
    assert!(pictures.get(300).is_none());
    // A Show brings the picture back and the slot is its own again.
    pictures.apply(show(300, 7, 8));
    assert_eq!(pictures.info(300, IN_USE, None, (0, 0)), Some(1));
    assert_eq!(pictures.get(300).map(|p| p.z_order), Some(0));
    pictures.apply(erase((300, 300), 0));
    pictures.set_keep_erased_slots(false);
    assert_eq!(pictures.info(300, X, None, (0, 0)), Some(-1));
}

#[test]
fn a_load_clears_the_retained_erased_slots() {
    use picture_field::X;
    let mut pictures = erased_slot(true);
    pictures.replace(Vec::new());
    assert_eq!(pictures.info(300, X, None, (0, 0)), Some(-1));
}

/// `X`, `Y`, `WIDTH`, `HEIGHT` and "in use" of picture 300, as command 124 reads them.
fn erased_geometry(pictures: &Pictures) -> [Option<i32>; 5] {
    use picture_field::{HEIGHT, IN_USE, WIDTH, X, Y};
    [X, Y, WIDTH, HEIGHT, IN_USE]
        .map(|field| pictures.info(300, field, Some(&FixedMetrics), (0, 0)))
}

const RETAINED_GEOMETRY: [Option<i32>; 5] = [Some(30), Some(40), Some(64), Some(32), Some(0)];
const GONE_GEOMETRY: [Option<i32>; 5] = [Some(-1), Some(-1), Some(-1), Some(-1), Some(0)];

#[test]
fn a_retained_erased_slot_is_readable_only_until_the_tick_ends() {
    let mut pictures = erased_slot(true);
    assert_eq!(erased_geometry(&pictures), RETAINED_GEOMETRY);
    pictures.tick();
    assert_eq!(erased_geometry(&pictures), GONE_GEOMETRY);
}

#[test]
fn a_delayed_command_keeps_its_erased_slots_until_it_has_run() {
    // A single ID, a range ending on the ID, and the same range written backwards.
    for ids in [(300, 300), (298, 300), (300, 298)] {
        let mut pictures = erased_slot(true);
        pictures.apply(PictureCommand {
            ids,
            delay: 2,
            action: PictureAction::Move(PictureChange::default()),
        });
        // An erased neighbour no command names goes at once.
        pictures.apply(show(301, 0, 0));
        pictures.apply(erase_now(301, 301));
        for _ in 0..2 {
            pictures.tick();
            assert_eq!(erased_geometry(&pictures), RETAINED_GEOMETRY, "{ids:?}");
            assert_eq!(pictures.info(301, picture_field::X, None, (0, 0)), Some(-1));
        }
        // The command runs on this tick, and the slot goes at its end.
        pictures.tick();
        assert_eq!(erased_geometry(&pictures), GONE_GEOMETRY, "{ids:?}");
    }
}

#[test]
fn an_erased_slot_is_not_readable_in_the_same_tick_from_the_version_gate() {
    assert_eq!(erased_geometry(&erased_slot(false)), GONE_GEOMETRY);
}

#[test]
fn mask_flag_reaches_shown_and_delayed_pictures_and_resets() {
    let mut pictures = Pictures::new();
    pictures.apply(show(1, 0, 0));
    pictures.apply(show(5, 0, 0));
    let mut delayed = show(3, 0, 0);
    delayed.delay = 2;
    pictures.apply(delayed);
    // Command 290 target 3 type 1 over 1..=3: the shown 1 and the delayed 3, not 5.
    pictures.set_mask_range(1, 3, true);
    assert!(pictures.get(1).is_some_and(|p| p.mask_enabled));
    assert!(pictures.get(5).is_some_and(|p| !p.mask_enabled));
    for _ in 0..4 {
        pictures.tick();
    }
    assert!(
        pictures.get(3).is_some_and(|p| p.mask_enabled),
        "the delayed Show takes it"
    );
    // A show over a shown picture keeps it; type 2 turns it off; type 0 clears all.
    pictures.apply(show(1, 4, 4));
    assert!(pictures.get(1).is_some_and(|p| p.mask_enabled));
    pictures.set_mask_range(3, 3, false);
    assert!(pictures.get(3).is_some_and(|p| !p.mask_enabled));
    pictures.reset_masks();
    assert!(pictures.iter().all(|(_, p)| !p.mask_enabled));
    // A new picture under an erased ID starts unmasked.
    pictures.set_mask_range(5, 5, true);
    pictures.apply(erase((5, 5), 0));
    pictures.tick();
    pictures.apply(show(5, 0, 0));
    assert!(pictures.get(5).is_some_and(|p| !p.mask_enabled));
}

#[test]
fn mask_flags_round_trip_for_a_savestate() {
    let mut pictures = Pictures::new();
    pictures.apply(show(2, 0, 0));
    let mut delayed = show(9, 0, 0);
    delayed.delay = 5;
    pictures.apply(delayed);
    pictures.set_mask_range(0, 10, true);
    let flags = pictures.mask_flags();
    assert_eq!(flags, [vec![2], vec![9], vec![]]);
    let mut other = pictures.clone();
    other.reset_masks();
    other.restore_mask_flags(flags);
    assert_eq!(other, pictures);
}

fn attach_to_hero(pictures: &mut Pictures, id: i32) {
    pictures.attachments_mut().apply(
        crate::actor::RouteTarget::Hero,
        PictureAttach {
            picture: id,
            op: AttachOp::Attach(AttachLayer::BehindCharacter),
            no_map_zoom: false,
        },
    );
}

#[test]
fn an_instant_erase_takes_the_picture_off_its_character() {
    let mut pictures = Pictures::new();
    pictures.apply(show(5, 0, 0));
    pictures.apply(show(6, 0, 0));
    attach_to_hero(&mut pictures, 5);
    attach_to_hero(&mut pictures, 6);
    pictures.apply(erase((5, 5), 0));
    assert!(pictures.attachments().get(5).is_none());
    assert!(
        pictures.attachments().get(6).is_some(),
        "only the erased one"
    );
    // A new show of the ID is not attached.
    pictures.apply(show(5, 0, 0));
    assert!(pictures.attachments().get(5).is_none());
}

#[test]
fn a_timed_erase_takes_the_picture_off_when_it_ends() {
    let mut pictures = Pictures::new();
    pictures.apply(show(5, 0, 0));
    attach_to_hero(&mut pictures, 5);
    pictures.apply(erase((5, 5), 3));
    pictures.tick();
    assert!(
        pictures.attachments().get(5).is_some(),
        "still attached while it fades out"
    );
    for _ in 0..3 {
        pictures.tick();
    }
    assert!(pictures.get(5).is_none());
    assert!(pictures.attachments().get(5).is_none());
}

fn effect(id: i32, effect: PictureEffect) -> PictureCommand {
    PictureCommand {
        ids: (id, id),
        delay: 0,
        action: PictureAction::Effect(effect),
    }
}

#[test]
fn only_a_once_pattern_switch_writes_the_pictures_own_pattern() {
    use crate::picture_effect::PatternMode;

    // The pattern the picture holds and the one its switch shows, after 8 ticks.
    let after = |mode| {
        let mut pictures = Pictures::default();
        pictures.apply(show(1, 0, 0));
        pictures.apply(effect(
            1,
            PictureEffect::AutoPattern {
                first: 2,
                last: 4,
                interval: 2,
                mode,
            },
        ));
        let start = pictures.get(1).unwrap().pattern;
        for _ in 0..8 {
            pictures.tick();
        }
        let picture = pictures.get(1).unwrap();
        (start, picture.pattern, picture.effects.pattern().is_some())
    };
    // Once writes from the command on, keeps the last pattern and is then dropped.
    assert_eq!(after(PatternMode::Once), (2, 4, false));
    assert_eq!(after(PatternMode::Loop), (1, 1, true));
    assert_eq!(after(PatternMode::RoundTrip), (1, 1, true));
}

#[test]
fn filters_stack_on_file_pictures_only() {
    use crate::picture_effect::PictureFilter;

    let mut pictures = Pictures::default();
    pictures.apply(show(1, 0, 0));
    pictures.apply(show_text(2, "text"));
    let gauss = PictureFilter::Gauss { strength: 3 };
    for id in [1, 2] {
        for filter in [PictureFilter::Invert, gauss, PictureFilter::Invert] {
            pictures.apply(effect(id, PictureEffect::Filter(filter)));
        }
    }
    assert_eq!(
        pictures.get(1).unwrap().filters,
        [PictureFilter::Invert, gauss, PictureFilter::Invert]
    );
    assert!(pictures.get(2).unwrap().filters.is_empty());
}

#[test]
fn a_filter_reset_an_effect_reset_and_a_show_empty_the_filter_stack() {
    use crate::picture_effect::PictureFilter;

    for emptying in [
        effect(1, PictureEffect::ResetFilters),
        effect(1, PictureEffect::ResetEffects),
        show(1, 0, 0),
    ] {
        let mut pictures = Pictures::default();
        pictures.apply(show(1, 0, 0));
        pictures.apply(effect(1, PictureEffect::Filter(PictureFilter::Invert)));
        assert_eq!(pictures.get(1).unwrap().filters.len(), 1);
        pictures.apply(emptying.clone());
        assert!(pictures.get(1).unwrap().filters.is_empty(), "{emptying:?}");
    }
}

/// A shown picture three frames into a ten frame move from x = 0 to x = 100.
fn three_frames_into_a_move() -> Pictures {
    let mut pictures = Pictures::new();
    pictures.apply(show(1, 0, 0));
    pictures.apply(moved(
        1,
        PictureChange {
            x: Some(100),
            duration: 10,
            ..PictureChange::default()
        },
    ));
    for _ in 0..3 {
        pictures.tick();
    }
    assert_eq!(at(&pictures, 1), (30, 0));
    pictures
}

/// A change by `(0, 0)` over five frames: its target is where it started from.
fn stay() -> PictureChange {
    PictureChange {
        x: Some(0),
        y: Some(0),
        relative: true,
        duration: 5,
        ..PictureChange::default()
    }
}

#[test]
fn a_show_or_a_move_over_a_motion_steps_it_exactly_once() {
    let interrupting_show = PictureCommand {
        ids: (1, 1),
        delay: 0,
        action: PictureAction::Show {
            source: file("Picture/B.png"),
            change: stay(),
        },
    };
    for command in [interrupting_show, moved(1, stay())] {
        for (frame_step, x) in [(1, 40), (2, 50), (0, 40)] {
            let mut pictures = three_frames_into_a_move();
            pictures.apply_measured_by(command.clone(), None, frame_step);
            let picture = pictures.get(1).unwrap();
            assert_eq!((picture.look.x, picture.target().x), (x, x), "{command:?}");
        }
    }
}

#[test]
fn an_interrupt_with_one_frame_left_starts_from_the_destination() {
    let mut pictures = three_frames_into_a_move();
    for _ in 0..6 {
        pictures.tick();
    }
    pictures.apply(moved(1, stay()));
    let picture = pictures.get(1).unwrap();
    assert_eq!((picture.look.x, picture.target().x), (100, 100));
}

#[test]
fn an_erase_does_not_step_the_motion_it_interrupts() {
    let mut pictures = three_frames_into_a_move();
    pictures.apply(erase((1, 1), 5));
    assert_eq!(at(&pictures, 1), (30, 0));
}

#[test]
fn a_motion_rounds_toward_its_destination_in_both_directions() {
    // A third of the way: 10 + (0 - 10) * 2 / 3 = 4, and 0 + (10 - 0) * 2 / 3 = 6.
    for (from, to, x) in [(0, 10, 4), (10, 0, 6)] {
        let mut pictures = Pictures::new();
        pictures.apply(show(1, from, 0));
        pictures.apply(moved(
            1,
            PictureChange {
                x: Some(to),
                duration: 3,
                ..PictureChange::default()
            },
        ));
        pictures.tick();
        assert_eq!(at(&pictures, 1), (x, 0), "{from} to {to}");
    }
}

fn text(content: &str) -> PictureSource {
    PictureSource::Text(ExpandedText {
        lines: vec![TextLine::plain(content, Align::Left)],
        ..ExpandedText::default()
    })
}

fn show_source(source: PictureSource, change: PictureChange) -> PictureCommand {
    PictureCommand {
        ids: (1, 1),
        delay: 0,
        action: PictureAction::Show { source, change },
    }
}

/// `pic150_interrupted_move_and_show_predec`: the Y read after the second Move and after the
/// Show that interrupts it, for a table that preserves motion or not.
fn interrupted_move_then_show(preserves_motion: bool) -> (i32, i32) {
    let down = |y| PictureChange {
        y: Some(y),
        relative: true,
        duration: 5,
        ..PictureChange::default()
    };
    let y = |pictures: &Pictures| pictures.info(1, picture_field::Y, None, (0, 0)).unwrap();
    let mut pictures = Pictures::new();
    pictures.set_show_preserves_motion(preserves_motion);
    pictures.apply(show_source(text(r"\L<M>"), PictureChange::default()));
    pictures.apply(moved(1, down(100)));
    pictures.tick();
    pictures.apply(moved(1, down(100)));
    let moving = y(&pictures);
    pictures.tick();
    pictures.apply(show_source(text(r"\L<M>"), down(0)));
    (moving, y(&pictures))
}

#[test]
fn a_ver_1_text_show_over_a_moving_picture_starts_afresh() {
    assert_eq!(interrupted_move_then_show(false), (40, 0));
}

#[test]
fn a_ver_2_text_show_over_a_moving_picture_keeps_its_motion() {
    assert_eq!(interrupted_move_then_show(true), (40, 80));
}

/// Like [`interrupted_move_then_show`], over a window picture (a `<LINE>` window) that the
/// second Show names again unchanged.
fn interrupted_move_then_window_show(preserves_motion: bool) -> (i32, i32) {
    let window = || PictureSource::Window {
        file: "<LINE>".into(),
        width: 64,
        height: 16,
    };
    let down = |y| PictureChange {
        y: Some(y),
        relative: true,
        duration: 5,
        ..PictureChange::default()
    };
    let y = |pictures: &Pictures| pictures.info(1, picture_field::Y, None, (0, 0)).unwrap();
    let mut pictures = Pictures::new();
    pictures.set_show_preserves_motion(preserves_motion);
    pictures.apply(show_source(window(), PictureChange::default()));
    pictures.apply(moved(1, down(100)));
    pictures.tick();
    pictures.apply(moved(1, down(100)));
    let moving = y(&pictures);
    pictures.tick();
    pictures.apply(show_source(window(), down(0)));
    (moving, y(&pictures))
}

#[test]
fn a_ver_1_window_show_over_the_same_window_starts_afresh() {
    assert_eq!(interrupted_move_then_window_show(false), (40, 0));
}

#[test]
fn a_ver_2_window_show_over_the_same_window_keeps_its_motion() {
    assert_eq!(interrupted_move_then_window_show(true), (40, 80));
}

/// Picture 1, shown from `first` with a Z order and attached to the hero, three frames into
/// a move to x 100 over ten, then shown from `second` 0 pixels further: its x, Z order and
/// whether it is still attached.
fn shown_over(preserves_motion: bool, first: &str, second: &str) -> (i32, i32, bool) {
    let mut pictures = Pictures::new();
    pictures.set_show_preserves_motion(preserves_motion);
    pictures.apply(show_file(1, first));
    attach_to_hero(&mut pictures, 1);
    pictures.apply(effect_cmd(1, PictureEffect::ZOrder(7)));
    pictures.apply(moved(
        1,
        PictureChange {
            x: Some(100),
            duration: 10,
            ..PictureChange::default()
        },
    ));
    for _ in 0..3 {
        pictures.tick();
    }
    pictures.apply(show_source(
        file(second),
        PictureChange {
            x: Some(0),
            relative: true,
            ..PictureChange::default()
        },
    ));
    (
        at(&pictures, 1).0,
        pictures.get(1).unwrap().z_order,
        pictures.attachments().get(1).is_some(),
    )
}

#[test]
fn a_ver_1_show_of_another_source_keeps_the_picture() {
    // Both go on from the step before the interrupted position, 40, as the relative target.
    for preserves_motion in [false, true] {
        assert_eq!(
            shown_over(preserves_motion, "Picture/A.png", "Picture/B.png"),
            (40, 7, true),
            "preserves motion: {preserves_motion}"
        );
    }
}

#[test]
fn a_ver_1_show_of_another_source_keeps_effects_mask_and_age() {
    let mut pictures = Pictures::new();
    pictures.set_show_preserves_motion(false);
    pictures.apply(show_file(1, "Picture/A.png"));
    pictures.apply(effect_cmd(
        1,
        PictureEffect::AdjustColor {
            color: [200, 100, 50],
            duration: 0,
        },
    ));
    pictures.shown.get_mut(&1).unwrap().mask_enabled = true;
    let old = pictures.get(1).unwrap().clone();
    pictures.apply(show_file(2, "Picture/A.png"));
    pictures.apply(show_source(text("M"), PictureChange::default()));
    let new = pictures.get(1).unwrap();
    assert_ne!(old.effects, PictureEffects::default());
    assert_eq!(
        (new.effects, new.mask_enabled, new.shown_at),
        (old.effects, true, old.shown_at)
    );
}

#[test]
fn a_ver_1_show_of_the_same_file_keeps_the_motion() {
    assert_eq!(
        shown_over(false, "Picture/A.png", "Picture/A.png"),
        (40, 7, true)
    );
}

#[test]
fn a_ver_1_show_over_a_fading_picture_still_revives_it() {
    let mut pictures = Pictures::new();
    pictures.set_show_preserves_motion(false);
    pictures.apply(show(1, 0, 0));
    pictures.apply(effect_cmd(1, PictureEffect::ZOrder(7)));
    pictures.apply(erase((1, 1), 4));
    pictures.tick();
    pictures.apply(show_source(text("M"), PictureChange::default()));
    assert_eq!(pictures.get(1).unwrap().z_order, 7);
}

#[test]
fn a_ver_1_linked_show_of_another_source_is_set_against_the_camera() {
    // The picture shown before is linked, so a linked offset is kept as it is.
    let mut pictures = Pictures::new();
    pictures.set_show_preserves_motion(false);
    pictures.set_camera((30, 40));
    pictures.apply(show_with(1, linked(5, 6)));
    pictures.apply(show_source(
        text("M"),
        PictureChange {
            relative: true,
            ..linked(1, 2)
        },
    ));
    assert_eq!(at(&pictures, 1), (36, 48));
    assert!(pictures.get(1).unwrap().link_to_scroll);
}

/// Picture 1, shown linked at (5, 6) under a camera at (30, 40), then shown from another
/// file unlinked, offset by (100, 200) at double width, over `duration` frames.
fn unlinked_over_linked(preserves_motion: bool, duration: u32) -> Pictures {
    let mut pictures = Pictures::new();
    pictures.set_show_preserves_motion(preserves_motion);
    pictures.set_camera((30, 40));
    pictures.apply(show_with(1, linked(5, 6)));
    pictures.tick();
    pictures.apply(show_source(
        file("Picture/B.png"),
        PictureChange {
            x: Some(100),
            y: Some(200),
            relative: true,
            zoom_width: Some(200),
            duration,
            ..PictureChange::default()
        },
    ));
    pictures
}

/// Picture 1's position, opacity and horizontal zoom.
fn start_look(pictures: &Pictures) -> (i32, i32, i32, i32) {
    let look = look(pictures, 1);
    (look.x, look.y, look.opacity, look.zoom_width)
}

#[test]
fn a_linked_relative_show_of_another_source_ends_alike_in_both_versions() {
    // Leaving the link turns the offset into (70, 160), added to (35, 46).
    for preserves_motion in [false, true] {
        let pictures = unlinked_over_linked(preserves_motion, 0);
        let picture = pictures.get(1).unwrap();
        assert_eq!(start_look(&pictures), (105, 206, 255, 200));
        assert!(!picture.link_to_scroll && !picture.is_moving());
    }
}

#[test]
fn only_a_ver_1_show_of_another_source_restarts_the_transition() {
    // Ver 1 starts at the converted offset itself, transparent and already zoomed.
    for (preserves_motion, start, halfway) in [
        (false, (70, 160, 0, 200), (88, 183, 128, 200)),
        (true, (35, 46, 255, 100), (70, 126, 255, 150)),
    ] {
        let mut pictures = unlinked_over_linked(preserves_motion, 2);
        let target = pictures.get(1).unwrap().target();
        assert_eq!((target.x, target.y, target.opacity), (105, 206, 255));
        assert_eq!(start_look(&pictures), start);
        pictures.tick();
        assert_eq!(start_look(&pictures), halfway);
        pictures.tick();
        assert_eq!(start_look(&pictures), (105, 206, 255, 200));
    }
}

fn z_cmd(id: i32, z: i32) -> PictureCommand {
    effect_cmd(id, PictureEffect::ZOrder(z))
}

/// Three 64 x 32 pictures all covering (110, 60): 1 at Z 5, 2 at Z 5, 3 at Z 1.
fn stacked_pictures() -> Pictures {
    let mut pictures = Pictures::new();
    for id in 1..=3 {
        pictures.apply_measured(show(id, 100, 50), Some(&FixedMetrics));
    }
    pictures.apply(z_cmd(1, 5));
    pictures.apply(z_cmd(2, 5));
    pictures.apply(z_cmd(3, 1));
    pictures
}

#[test]
fn top_picture_by_z_order_breaks_ties_with_the_higher_id() {
    let pictures = stacked_pictures();
    assert_eq!(
        pictures.top_picture_at((110, 60), Some(&FixedMetrics), true),
        2
    );
    // A higher Z order beats a higher ID.
    let mut pictures = pictures;
    pictures.apply(z_cmd(1, 9));
    assert_eq!(
        pictures.top_picture_at((110, 60), Some(&FixedMetrics), true),
        1
    );
}

#[test]
fn top_picture_by_id_ignores_the_z_order() {
    let mut pictures = stacked_pictures();
    pictures.apply(z_cmd(1, 9));
    assert_eq!(
        pictures.top_picture_at((110, 60), Some(&FixedMetrics), false),
        3
    );
}

#[test]
fn top_picture_misses_read_the_sentinel() {
    let pictures = stacked_pictures();
    for by_z in [true, false] {
        assert_eq!(
            pictures.top_picture_at((0, 0), Some(&FixedMetrics), by_z),
            NO_PICTURE_AT
        );
    }
    assert_eq!(NO_PICTURE_AT, -2_000_000_000);
    // A picture the host cannot measure has no box to hit.
    assert_eq!(
        pictures.top_picture_at((110, 60), None, true),
        NO_PICTURE_AT
    );
}

#[test]
fn top_picture_skips_erased_pictures() {
    let mut pictures = stacked_pictures();
    pictures.apply(erase_now(2, 3));
    assert_eq!(
        pictures.top_picture_at((110, 60), Some(&FixedMetrics), true),
        1
    );
    assert_eq!(
        pictures.top_picture_at((110, 60), Some(&FixedMetrics), false),
        1
    );
    pictures.apply(erase_now(1, 1));
    assert_eq!(
        pictures.top_picture_at((110, 60), Some(&FixedMetrics), false),
        NO_PICTURE_AT
    );
}

#[test]
fn top_picture_skips_a_show_still_waiting_on_its_delay() {
    let mut pictures = Pictures::new();
    let mut waiting = show(4, 100, 50);
    waiting.delay = 5;
    pictures.apply_measured(waiting, Some(&FixedMetrics));
    assert_eq!(
        pictures.top_picture_at((110, 60), Some(&FixedMetrics), false),
        NO_PICTURE_AT
    );
}

#[test]
fn a_new_video_picture_and_a_changed_source_reset_the_video_playback_state() {
    use crate::picture_effect::VideoPlayback;

    let defaults = VideoPlayback {
        playing: true,
        speed_pct: 100,
        volume_pct: 100,
    };
    let mut pictures = Pictures::new();
    pictures.apply(show_file(1, "Movie/A.ogv"));
    let paused = |pictures: &mut Pictures| {
        pictures.apply(effect(1, PictureEffect::VideoSpeed(0)));
        pictures.apply(effect(1, PictureEffect::VideoVolume(20)));
        pictures.apply(effect(1, PictureEffect::VideoSeek(900)));
    };
    paused(&mut pictures);
    assert_eq!(
        pictures.get(1).unwrap().effects.video_playback_state(),
        VideoPlayback {
            playing: false,
            speed_pct: 0,
            volume_pct: 20,
        }
    );
    // The same video shown again (a move or fade) keeps its state.
    pictures.apply(show_file(1, "Movie/A.ogv"));
    assert!(
        !pictures
            .get(1)
            .unwrap()
            .effects
            .video_playback_state()
            .playing
    );
    assert_eq!(pictures.take_video_seek_ms(1), Some(900));
    assert_eq!(pictures.take_video_seek_ms(1), None);
    // Another video under the ID starts afresh.
    paused(&mut pictures);
    pictures.apply(show_file(1, "Movie/B.ogv"));
    assert_eq!(
        pictures.get(1).unwrap().effects.video_playback_state(),
        defaults
    );
    assert_eq!(pictures.take_video_seek_ms(1), None);
}

#[test]
fn a_delayed_video_show_starts_with_the_defaults_whatever_waited_for_it() {
    use crate::picture_effect::VideoPlayback;

    let mut pictures = Pictures::new();
    let mut delayed = show_file(3, "Movie/A.mp4");
    delayed.delay = 2;
    pictures.apply(delayed);
    pictures.apply(effect(3, PictureEffect::VideoSpeed(0)));
    pictures.apply(effect(3, PictureEffect::VideoVolume(5)));
    for _ in 0..3 {
        pictures.tick();
    }
    assert_eq!(
        pictures.get(3).unwrap().effects.video_playback_state(),
        VideoPlayback {
            playing: true,
            speed_pct: 100,
            volume_pct: 100,
        }
    );
}

fn id_copy(range: (i32, i32), source: i32, remove_source: bool, delay: u32) -> PictureCommand {
    PictureCommand {
        delay,
        ..effect_on(
            range,
            PictureEffect::IdCopy {
                source,
                remove_source,
            },
        )
    }
}

/// Picture 5 with a Z-order and a Shift effect, picture 8 a different one.
fn copy_fixture() -> Pictures {
    let mut pictures = Pictures::new();
    pictures.apply(show(5, 10, 20));
    pictures.apply(show_file(8, "Picture/B.png"));
    pictures.apply(effect_cmd(5, PictureEffect::ZOrder(4)));
    pictures.apply(effect_cmd(5, SHIFT_7_3));
    pictures
}

#[test]
fn id_copy_clones_the_source_over_a_range_and_replaces_targets() {
    let mut pictures = copy_fixture();
    pictures.apply(id_copy((7, 9), 5, false, 0));
    let source = pictures.get(5).unwrap().clone();
    for id in [7, 8, 9] {
        assert_eq!(pictures.get(id), Some(&source), "id {id}");
    }
    assert_eq!(source.z_order, 4);
    assert_eq!(source.source, file("Picture/A.png"));
}

#[test]
fn id_copy_to_one_id_keeps_the_source() {
    let mut pictures = copy_fixture();
    pictures.apply(id_copy((6, 6), 5, false, 0));
    assert_eq!(pictures.get(6), pictures.get(5));
    assert!(pictures.get(5).is_some());
}

#[test]
fn id_copy_clears_an_erased_slot_of_the_target() {
    let mut pictures = copy_fixture();
    pictures.set_keep_erased_slots(true);
    pictures.apply(erase_now(8, 8));
    assert!(pictures.erased_slots.contains_key(&8));
    pictures.apply(id_copy((8, 8), 5, false, 0));
    assert!(!pictures.erased_slots.contains_key(&8));
    assert_eq!(pictures.get(8), pictures.get(5));
}

#[test]
fn id_copy_and_move_ignore_a_missing_source() {
    for remove_source in [false, true] {
        let mut pictures = copy_fixture();
        pictures.apply(id_copy((1, 3), 99, remove_source, 0));
        assert!(pictures.get(1).is_none());
        assert!(pictures.get(5).is_some());
    }
}

#[test]
fn id_copy_and_move_onto_the_source_alone_change_nothing() {
    for remove_source in [false, true] {
        let mut pictures = copy_fixture();
        let before = pictures.get(5).cloned();
        pictures.apply(id_copy((5, 5), 5, remove_source, 0));
        assert_eq!(pictures.get(5).cloned(), before);
    }
}

#[test]
fn id_move_erases_the_source_and_places_the_clone() {
    let mut pictures = copy_fixture();
    let before = pictures.get(5).cloned().unwrap();
    pictures.apply(id_copy((10, 11), 5, true, 0));
    assert!(pictures.get(5).is_none());
    assert_eq!(pictures.get(10), Some(&before));
    assert_eq!(pictures.get(11), Some(&before));
}

#[test]
fn delayed_id_copy_and_move_run_when_the_delay_ends() {
    let mut pictures = copy_fixture();
    pictures.apply(id_copy((10, 10), 5, true, 2));
    assert!(pictures.get(10).is_none());
    assert!(pictures.get(5).is_some());
    pictures.tick();
    pictures.tick();
    assert!(pictures.get(10).is_none());
    pictures.tick();
    assert!(pictures.get(10).is_some());
    assert!(pictures.get(5).is_none());
}
