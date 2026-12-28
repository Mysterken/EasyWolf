//! Titles the menu font cannot draw are images: they are fitted to their room as other titles
//! are, and the question about a game keeps its question mark beside the name.

use super::*;
use pretty_assertions::assert_eq;

const PHONE: (u32, u32) = (1060, 2376);

/// A title no label has room for on one line, in letters the menu font lacks.
const JAPANESE: &str = "灯火の道と七つの眠れる鐘の物語　完全版　追加シナリオ収録の特別な一本";

fn shelf(title: &str, size: (u32, u32)) -> SlintLauncher {
    let mut launcher = SlintLauncher::new();
    launcher.set_games(&[descriptor(title, false)], vec![String::new()]);
    launcher.resize(size.0, size.1);
    launcher.refresh();
    launcher
}

fn frame(launcher: &mut SlintLauncher) -> (Vec<u32>, usize) {
    let (width, height) = launcher.size();
    let mut frame = vec![0u32; width as usize * height as usize];
    launcher.render(&mut frame, width, height);
    (frame, width as usize)
}

/// The rows and columns of the window, within `across` and `down`, that hold white ink: what a
/// title is written in, and nothing under it.
fn ink(launcher: &mut SlintLauncher, across: (i32, i32), down: (i32, i32)) -> Vec<(i32, i32)> {
    let (frame, width) = frame(launcher);
    let mut ink = Vec::new();
    for y in down.0.max(0)..down.1 {
        for x in across.0.max(0)..across.1 {
            #[allow(clippy::cast_sign_loss)]
            let pixel = frame[y as usize * width + x as usize].to_be_bytes();
            if pixel[1..].iter().all(|&part| part > 200) {
                ink.push((x, y));
            }
        }
    }
    ink
}

/// How many lines of text `ink` makes: runs of rows parted by more than `gap` empty ones.
fn lines(ink: &[(i32, i32)], gap: i32) -> usize {
    let mut rows: Vec<i32> = ink.iter().map(|&(_, y)| y).collect();
    rows.sort_unstable();
    rows.dedup();
    usize::from(!rows.is_empty())
        + rows
            .windows(2)
            .filter(|pair| pair[1] - pair[0] > gap)
            .count()
}

fn logical(launcher: &SlintLauncher, length: f32) -> i32 {
    #[allow(clippy::cast_possible_truncation)]
    let pixels = (length * launcher.scale()) as i32;
    pixels
}

#[test]
fn a_pictured_title_takes_two_lines_on_its_card() {
    let mut launcher = shelf(JAPANESE, PHONE);
    let (x, y) = launcher.spot(LauncherSpot::Card(0));
    let half = logical(&launcher, 90.0);
    let below = (y + logical(&launcher, 60.0), y + logical(&launcher, 200.0));
    let title = ink(&mut launcher, (x - half, x + half), below);
    assert_eq!(lines(&title, 1), 2);
}

#[test]
fn a_pictured_title_takes_two_lines_on_its_sheet() {
    for size in [PHONE, (1280, 720)] {
        let mut launcher = shelf(JAPANESE, size);
        launcher.set_focused_index(0);
        assert!(launcher.open_focused_actions());
        launcher.refresh();
        let close = launcher.spot(LauncherSpot::Close);
        // The title starts right of the icon and ends left of the Play button or the cross.
        let left = close.0 - logical(&launcher, if size == PHONE { 275.0 } else { 700.0 });
        let right = close.0 - logical(&launcher, if size == PHONE { 25.0 } else { 200.0 });
        let around = (
            close.1 - logical(&launcher, 40.0),
            close.1 + logical(&launcher, 30.0),
        );
        let title = ink(&mut launcher, (left, right), around);
        assert_eq!(lines(&title, 1), 2, "{size:?}");
    }
}

#[test]
fn the_question_mark_follows_the_name() {
    for title in ["Tower", JAPANESE] {
        let mut launcher = shelf(title, (1280, 720));
        launcher.set_focused_index(0);
        assert!(launcher.open_focused_actions());
        launcher.refresh();
        tap(&mut launcher, LauncherSpot::RemoveRow);
        launcher.refresh();
        let cancel = launcher.spot(LauncherSpot::CancelRemove);
        let confirm = launcher.spot(LauncherSpot::ConfirmRemove);
        let half = (confirm.0 - cancel.0) / 2;
        let above = (
            cancel.1 - logical(&launcher, 250.0),
            cancel.1 - logical(&launcher, 40.0),
        );
        let ink = ink(&mut launcher, (cancel.0 - half, confirm.0 + half), above);
        // The last line of the question ends in the mark: no hole before it.
        let bottom = ink.iter().map(|&(_, y)| y).max().expect("a question");
        let mut columns: Vec<i32> = ink
            .iter()
            .filter(|&&(_, y)| y > bottom - logical(&launcher, 14.0))
            .map(|&(x, _)| x)
            .collect();
        columns.sort_unstable();
        let hole = columns.windows(2).map(|pair| pair[1] - pair[0]).max();
        assert!(hole < Some(logical(&launcher, 16.0)), "{title}: {hole:?}");
    }
}
