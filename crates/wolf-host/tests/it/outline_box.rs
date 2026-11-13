//! The native thickness of a `<SQUARE>...FRAME` outline (picture kind 0, `DrawBox` with fill 0), measured on the portrait box of the Sample's and v3's menu
//! at draw multiplier 2: box (182, 38), 96 x 96, in window pixels. Game.exe draws it one pixel
//! thick, not two; the engine draws the same (`wolf_render` test
//! `a_square_outline_is_one_pixel_thick_at_every_scale`). No other golden shows an outline box
//! (the v2 game and the UTF-8 3.x game hold `FRAME` squares in common events that no checkpoint shows).
//! Skipped without `.targets/`.

use std::path::PathBuf;

/// The box in window pixels: x, y, width, height.
const BOX: (u32, u32, u32, u32) = (182, 38, 96, 96);
/// Two outline rows would differ from the row inside by less than this; one is a clear step.
const STEP: i32 = 30;

fn red_at(frame: &image::RgbImage, x: u32, y: u32) -> i32 {
    i32::from(frame.get_pixel(x, y)[0])
}

/// Counts the outline rows or columns along each side of the box in `path`: the outline pixel is a
/// step above both its neighbours along the normal, a second outline pixel would not be.
fn thickness(path: &str) -> Option<[u32; 4]> {
    let file = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.targets")
        .join(path);
    let Ok(frame) = image::open(&file) else {
        eprintln!("skipped: {} not found", file.display());
        return None;
    };
    let frame = frame.to_rgb8();
    let (x, y, w, h) = BOX;
    let (mx, my) = (x + w / 2, y + h / 2);
    // For each side: the outline pixel, then the next pixel toward the inside.
    let sides = [
        ((mx, y), (mx, y + 1)),
        ((mx, y + h - 1), (mx, y + h - 2)),
        ((x, my), (x + 1, my)),
        ((x + w - 1, my), (x + w - 2, my)),
    ];
    Some(sides.map(|((ox, oy), (ix, iy))| {
        let edge = red_at(&frame, ox, oy);
        // The inside pixel next to the edge: 2 if it is as bright as the edge (a thick outline).
        if (edge - red_at(&frame, ix, iy)).abs() > STEP {
            1
        } else {
            2
        }
    }))
}

#[test]
fn the_native_outline_of_the_portrait_box_is_one_pixel_thick() {
    for path in [
        "wolf_game/goldens/05_main_menu.png",
        "wolf_game/goldens_load/05_menu_after_load.png",
        "wolf_game_v3/goldens/05_main_menu.png",
    ] {
        if let Some(sides) = thickness(path) {
            assert_eq!(sides, [1; 4], "{path}: top, bottom, left, right");
        }
    }
}
