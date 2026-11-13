//! A byte budget on the decoded pictures never changes a frame.
//!
//! Each reference game in `.targets/` is run twice on the same ticks, confirm pressed now and
//! then to leave the title for the first map: once with every picture kept, once with a budget of
//! one byte (every picture that is not on screen is dropped after each tick and decoded again
//! when shown again). The frames must be pixel for pixel the same, tick by tick, and the bounded
//! run must really have dropped pictures. A game whose folder is absent is skipped.

use std::path::PathBuf;
use std::rc::Rc;

use wolf_core::InputSnapshot;
use wolf_host::{AssetLoader, EngineHost, open_dir_files};
use wolf_render::FrameBuffer;

/// Ticks run on each game: the title, and the first map once confirm has been pressed.
const TICKS: u32 = 240;

/// The frames of `TICKS` ticks of the game in `data`, and the pictures dropped on the way.
fn run(data: &std::path::Path, budget: Option<usize>) -> (Vec<FrameBuffer>, u64) {
    let files = open_dir_files(data);
    let mut host = EngineHost::new(AssetLoader::load_from(Some(Rc::clone(&files))));
    host.set_texture_budget(budget);
    let mut frames = Vec::new();
    for tick in 0..TICKS {
        host.input = InputSnapshot {
            action: tick % 10 < 2,
            ..InputSnapshot::default()
        };
        host.step();
        host.render();
        frames.push(host.presentation().clone());
    }
    (frames, host.texture_evictions())
}

/// `drops`: whether the game shows a picture and then another in these ticks, so that the budget
/// has something to drop (a v2.x Wolf game's title keeps its one picture on screen throughout).
fn same_frames_with_a_tiny_budget(game: &str, drops: bool) {
    let data = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.targets")
        .join(game)
        .join("Data");
    if !data.is_dir() {
        eprintln!("skipped {game}: {} not found", data.display());
        return;
    }
    let (unbounded, none) = run(&data, None);
    let (bounded, dropped) = run(&data, Some(1));
    assert_eq!(none, 0);
    assert!(!drops || dropped > 0, "{game}: the budget dropped nothing");
    for (tick, (a, b)) in unbounded.iter().zip(&bounded).enumerate() {
        assert!(a == b, "{game}: frame {tick} differs under the budget");
    }
}

#[test]
fn v300_utf8_draws_the_same_frames_under_a_tiny_budget() {
    same_frames_with_a_tiny_budget("v300_utf8", true);
}

#[test]
fn mad_father_draws_the_same_frames_under_a_tiny_budget() {
    same_frames_with_a_tiny_budget("v200", false);
}

#[test]
fn the_sample_game_draws_the_same_frames_under_a_tiny_budget() {
    same_frames_with_a_tiny_budget("wolf_game_v3733_ja", true);
}
