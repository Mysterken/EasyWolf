//! Text is drawn at the size the layout asks for, on dense screens as on others. The software
//! renderer draws from the sizes built into the program and takes the largest one up to the
//! size asked for, so a size that was not built in shows smaller, whatever the layout says.

use super::*;

/// The height in window pixels of the letters of "Play" on the sheet's button.
fn play_letters(size: (u32, u32)) -> (f32, f32) {
    let mut launcher = launcher(1, size);
    launcher.set_focused_index(0);
    assert!(launcher.open_focused_actions());
    launcher.refresh();
    let (center_x, center_y) = launcher.spot(LauncherSpot::Play);
    let scale = launcher.scale();
    let (width, height) = launcher.size();
    let mut frame = vec![0u32; width as usize * height as usize];
    launcher.render(&mut frame, width, height);
    #[allow(clippy::cast_possible_truncation)]
    let (across, down) = ((50.0 * scale) as i32, (20.0 * scale) as i32);
    // The word is right of the middle, the triangle left of it: dark ink on the light button.
    let rows: Vec<i32> = (center_y - down..center_y + down)
        .filter(|&y| {
            (center_x..center_x + across).any(|x| {
                #[allow(clippy::cast_sign_loss)]
                let pixel = frame[y as usize * width as usize + x as usize];
                pixel.to_be_bytes()[2] < 128
            })
        })
        .collect();
    let tall = rows.last().unwrap() - rows.first().unwrap() + 1;
    #[allow(clippy::cast_precision_loss)]
    (tall as f32, scale)
}

#[test]
fn text_on_a_phone_sized_window_is_drawn_at_the_size_the_layout_asks_for() {
    // A phone upright and sideways, a small phone, and a larger one.
    for size in [(1080, 2400), (2400, 1080), (720, 1280), (1440, 3200)] {
        let (tall, scale) = play_letters(size);
        // "Play" is set in 15 logical pixels, and its letters, from the top of the "P" to
        // the foot of the "y", take about nine tenths of that.
        let asked = 15.0 * scale;
        assert!(
            tall > 0.75 * asked && tall < 1.15 * asked,
            "{size:?}: letters {tall} pixels tall, {asked} asked for"
        );
    }
}
