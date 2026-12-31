//! The screen of a game that starts: in sight only when the start takes a moment.

use super::*;
use crate::slint_platform::{advance_clock, hold_clock};
use pretty_assertions::assert_eq;
use std::time::Duration;

/// A library of `width` by `height` logical pixels whose clock only the test moves.
fn library(width: u32, height: u32) -> SlintLauncher {
    hold_clock();
    let mut launcher = SlintLauncher::new();
    launcher.set_pixel_scale(1.0);
    launcher.set_games(&games(3), vec![String::new(); 3]);
    launcher.resize(width, height);
    launcher.refresh();
    launcher
}

fn frame(launcher: &mut SlintLauncher, width: u32, height: u32) -> Vec<u8> {
    launcher.refresh();
    launcher.frame_bytes(width, height).to_vec()
}

fn pass(launcher: &mut SlintLauncher, milliseconds: u64) {
    // A host draws every frame: what is new on the screen starts its timers then.
    launcher.refresh();
    advance_clock(Duration::from_millis(milliseconds));
    launcher.advance(Duration::ZERO);
}

/// How many colours the frame has: one when nothing but the background shows.
fn colours(pixels: &[u8]) -> usize {
    let mut seen: Vec<&[u8]> = pixels
        .as_chunks::<4>()
        .0
        .iter()
        .map(|pixel| &pixel[..])
        .collect();
    seen.sort_unstable();
    seen.dedup();
    seen.len()
}

#[test]
fn a_quick_start_leaves_the_library_as_it_was() {
    let mut launcher = library(360, 780);
    let before = frame(&mut launcher, 360, 780);
    launcher.set_loading(Some(1));
    assert!(launcher.is_loading());
    pass(&mut launcher, 150);
    assert!(frame(&mut launcher, 360, 780) == before);
    launcher.set_loading(None);
    pass(&mut launcher, 150);
    assert!(!launcher.is_loading());
    assert!(frame(&mut launcher, 360, 780) == before);
}

#[test]
fn a_slow_start_shows_its_screen_until_it_ends_whatever_the_screen() {
    // A small phone, a folded one, one unfolded, one on its side and a computer.
    for (width, height) in [(320, 568), (353, 790), (678, 756), (792, 356), (1280, 800)] {
        let mut launcher = library(width, height);
        let before = frame(&mut launcher, width, height);
        launcher.set_loading(Some(1));
        pass(&mut launcher, 100);
        pass(&mut launcher, 150);
        let shown = frame(&mut launcher, width, height);
        assert!(shown != before, "{width}x{height}");
        // The corners are bare: nothing of the library is left around the middle.
        assert_eq!(shown[..4], shown[shown.len() - 4..], "{width}x{height}");
        // The bar moves.
        pass(&mut launcher, 300);
        assert!(
            frame(&mut launcher, width, height) != shown,
            "the bar stands"
        );
        launcher.set_loading(None);
        assert!(frame(&mut launcher, width, height) == before, "it stays");
    }
}

#[test]
fn a_hidden_library_stays_bare_until_the_screen_comes() {
    let mut launcher = library(360, 780);
    launcher.set_veiled(true);
    launcher.set_loading(Some(0));
    pass(&mut launcher, 150);
    assert_eq!(colours(&frame(&mut launcher, 360, 780)), 1);
    pass(&mut launcher, 100);
    assert!(colours(&frame(&mut launcher, 360, 780)) > 1);
}

#[test]
fn a_game_that_is_not_listed_has_no_loading_screen() {
    let mut launcher = library(360, 780);
    launcher.set_loading(Some(9));
    assert!(!launcher.is_loading());
}
