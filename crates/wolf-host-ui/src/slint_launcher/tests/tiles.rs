//! How many tiles a row of the shelf holds, and how large a game's icon is in its tile.

use super::*;
use pretty_assertions::assert_eq;

/// A phone's library `width` logical pixels wide.
fn phone(width: u32) -> SlintLauncher {
    let mut launcher = SlintLauncher::new();
    launcher.set_pixel_scale(1.0);
    launcher.set_games(&games(12), vec![String::new(); 12]);
    launcher.resize(width, 800);
    launcher.refresh();
    launcher
}

#[test]
fn a_phones_columns_follow_its_width() {
    for (width, columns) in [
        (320, 2),
        (353, 3),
        (360, 3),
        (600, 5),
        (678, 6),
        (792, 7),
        (959, 8),
        (960, 7),
        (1280, 9),
    ] {
        let mut launcher = phone(width);
        assert_eq!(launcher.columns(), columns, "{width} wide");
        let least = if width < 960 { 94.0 } else { 116.0 };
        let (tile, _) = launcher.tile_and_icon();
        assert!(tile >= least || columns == 2, "{width} wide: tile {tile}");
    }
}

/// The icon fills 81 % of its tile, whatever the screen and the size.
fn assert_share(launcher: &mut SlintLauncher, what: &str) {
    let (tile, icon) = launcher.tile_and_icon();
    assert!(
        (icon / tile - 0.81).abs() < 0.005,
        "{what}: tile {tile}, icon {icon}"
    );
}

#[test]
fn a_phones_icon_fills_most_of_its_tile() {
    for width in [320, 353, 678, 959, 1280] {
        assert_share(&mut phone(width), &format!("{width} wide"));
    }
}

#[test]
fn a_computers_icon_follows_the_tiles_at_every_size_of_the_slider() {
    let mut launcher = SlintLauncher::new();
    launcher.set_desktop("Ctrl+F");
    launcher.set_pixel_scale(1.0);
    launcher.set_games(&games(30), vec![String::new(); 30]);
    launcher.resize(1060, 650);
    launcher.refresh();
    assert_eq!(launcher.columns(), 7, "the usual size");
    let mut tiles = Vec::new();
    for size in [CARD_SIZES.0, CARD_SIZE, CARD_SIZES.1] {
        launcher.set_card_size(size);
        launcher.refresh();
        assert_share(&mut launcher, &format!("size {size}"));
        tiles.push(launcher.tile_and_icon().0);
    }
    assert!(tiles[0] < tiles[1] && tiles[1] < tiles[2], "{tiles:?}");
}
