//! A byte budget on the decoded pictures never changes a frame.
//!
//! Each official sample game (`sample_ja`, `sample_en`) is run twice on the same ticks, confirm pressed now and
//! then to leave the title for the first map: once with every picture kept, once with a budget of
//! one byte (every picture that is not on screen is dropped after each tick and decoded again
//! when shown again). The frames must be pixel for pixel the same, tick by tick, and the bounded
//! run must really have dropped pictures. A sample that is not installed is skipped.

use std::sync::Arc;

use wolf_core::InputSnapshot;
use wolf_host::{AssetLoader, EngineHost, open_dir_files};
use wolf_render::FrameBuffer;

/// Ticks run on each game: the title, and the first map once confirm has been pressed.
const TICKS: u32 = 240;

/// The frames of `TICKS` ticks of the game in `data`, and the pictures dropped on the way.
fn run(data: &std::path::Path, budget: Option<usize>) -> (Vec<FrameBuffer>, u64) {
    let files = open_dir_files(data);
    let mut host = EngineHost::new(AssetLoader::load_from(Some(Arc::clone(&files))));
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

/// The bounded run must drop pictures: the game shows one picture and then another in these ticks,
/// so the budget has something to drop.
fn same_frames_with_a_tiny_budget(game: &str) {
    let Some(data) = crate::fixtures::path(&format!("{game}/Data")) else {
        return;
    };
    let (unbounded, none) = run(&data, None);
    let (bounded, dropped) = run(&data, Some(1));
    assert_eq!(none, 0);
    assert!(dropped > 0, "{game}: the budget dropped nothing");
    for (tick, (a, b)) in unbounded.iter().zip(&bounded).enumerate() {
        assert!(a == b, "{game}: frame {tick} differs under the budget");
    }
}

#[test]
fn the_ja_sample_draws_the_same_frames_under_a_tiny_budget() {
    same_frames_with_a_tiny_budget("sample_ja");
}

#[test]
fn the_en_sample_draws_the_same_frames_under_a_tiny_budget() {
    same_frames_with_a_tiny_budget("sample_en");
}
