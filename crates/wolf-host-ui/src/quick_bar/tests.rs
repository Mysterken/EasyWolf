use super::*;
use pretty_assertions::assert_eq;

const W: u32 = 1280;
const H: u32 = 720;

fn center(bounds: HudBounds) -> (i32, i32) {
    (
        bounds.x + signed(bounds.width) / 2,
        bounds.y + signed(bounds.height) / 2,
    )
}

fn button_at(layout: &QuickBarLayout, button: QuickButton) -> (i32, i32) {
    let &(_, bounds) = layout
        .buttons
        .iter()
        .find(|(held, _)| *held == button)
        .expect("the strip has the button");
    center(bounds)
}

/// A finger taps the middle of `bounds` on `bar`.
fn tap(bar: &mut QuickBar, layout: &QuickBarLayout, (x, y): (i32, i32)) -> Option<QuickRelease> {
    bar.press(1, x, y, layout)?;
    bar.release(1, layout)
}

#[test]
fn a_closed_island_is_a_handle_hanging_from_the_middle_of_the_top_edge() {
    let bar = QuickBar::new();
    let layout = bar.layout(W, H, 2.0, 2.0);
    assert_eq!((layout.bounds.width, layout.bounds.height), (128, 28));
    assert_eq!(layout.bounds.y, 0);
    assert_eq!(layout.bounds.x, (signed(W) - 128) / 2);
    // Its touch area is 64 by 32 logical pixels, more than 48 by 32 and no more than that.
    assert_eq!((layout.handle.width, layout.handle.height), (128, 64));
    assert_eq!(center(layout.handle).0, signed(W) / 2);
    assert!(layout.buttons.is_empty() && layout.strip.is_none());
    // A small interface size does not make the touch area smaller.
    let small = bar.layout(W, H, 1.7, 2.0);
    assert_eq!((small.handle.width, small.handle.height), (128, 64));
    // A scale that makes no sense is taken as 1.
    assert_eq!(bar.layout(W, H, f32::NAN, 1.0).bounds.width, 64);
}

#[test]
fn below_a_camera_cutout_the_island_reaches_down_past_it() {
    let mut bar = QuickBar::new();
    let flat = bar.layout(W, H, 1.0, 1.0);
    bar.set_safe_top(40);
    let closed = bar.layout(W, H, 1.0, 1.0);
    assert_eq!(closed.bounds.height, flat.bounds.height + 40);
    assert_eq!(closed.handle.height, flat.handle.height + 40);
    bar.set_expanded(true);
    let open = bar.layout(W, H, 1.0, 1.0);
    assert!(open.buttons.iter().all(|&(_, at)| at.y >= 40));
}

#[test]
fn a_tap_on_the_handle_opens_the_island_and_another_closes_it() {
    let mut bar = QuickBar::new();
    let closed = bar.layout(W, H, 1.0, 1.0);
    let (x, y) = center(closed.handle);
    assert_eq!(bar.press(1, x, y, &closed), Some(QuickHit::Handle));
    assert!(!bar.is_expanded(), "only the lift acts");
    assert_eq!(bar.release(1, &closed), Some(QuickRelease::Taken));
    assert!(bar.is_expanded());
    let open = bar.layout(W, H, 1.0, 1.0);
    let strip = open.strip.expect("the island is open");
    assert_eq!(strip.y, 0);
    assert_eq!((strip.width, strip.height), (6 * 70, 74));
    assert_eq!(strip.x, (signed(W) - 6 * 70) / 2);
    assert_eq!(
        open.buttons.iter().map(|(b, _)| *b).collect::<Vec<_>>(),
        bar.buttons()
    );
    for &(button, at) in &open.buttons {
        assert!(at.width >= 44 && at.height >= 44, "{button:?}: {at:?}");
    }
    tap(&mut bar, &open, center(open.handle));
    assert!(!bar.is_expanded());
    // A press off the island is the game's.
    assert_eq!(bar.press(3, 10, 10, &open), None);
    assert!(bar.release(3, &open).is_none());
}

#[test]
fn pulling_the_handle_down_opens_the_island_and_pushing_up_closes_it() {
    let mut bar = QuickBar::new();
    let closed = bar.layout(W, H, 1.0, 1.0);
    let (x, y) = center(closed.handle);
    bar.press(1, x, y, &closed);
    assert!(bar.moved(1, x, y + 10, &closed));
    assert!(!bar.is_expanded(), "not far enough");
    bar.moved(1, x + 3, y + 20, &closed);
    assert!(bar.is_expanded());
    bar.release(1, &closed);
    assert!(bar.is_expanded(), "the lift after a pull does nothing more");

    // Pushing up anywhere on it closes it, and no action happens.
    let open = bar.layout(W, H, 1.0, 1.0);
    let (x, y) = button_at(&open, QuickButton::Settings);
    bar.press(2, x, y, &open);
    bar.moved(2, x, y - 24, &open);
    assert!(!bar.is_expanded());
    assert_eq!(bar.release(2, &open), Some(QuickRelease::Taken));
}

#[test]
fn a_tapped_action_is_reported_on_the_lift_and_a_dragged_one_is_not() {
    let mut bar = QuickBar::new();
    bar.set_expanded(true);
    let layout = bar.layout(W, H, 1.0, 1.0);
    for button in [QuickButton::Settings, QuickButton::FastForward] {
        let at = button_at(&layout, button);
        assert_eq!(
            tap(&mut bar, &layout, at),
            Some(QuickRelease::Tapped(button))
        );
        assert_eq!(bar.input(), InputSnapshot::default());
    }
    let (x, y) = button_at(&layout, QuickButton::Settings);
    bar.press(1, x, y, &layout);
    bar.moved(1, x + 30, y, &layout);
    assert_eq!(bar.release(1, &layout), Some(QuickRelease::Taken));
    assert!(bar.is_expanded(), "it stays open until it is closed");
}

#[test]
fn a_row_too_wide_for_the_window_scrolls_sideways() {
    let mut bar = QuickBar::new();
    bar.set_game_keys((0x10..0x14).map(QuickKey::Keyboard).collect());
    bar.set_expanded(true);
    let layout = bar.layout(390, 844, 1.0, 1.0);
    let strip = layout.strip.unwrap();
    assert!(
        strip.width <= 390 - 16 && layout.max_scroll > 0,
        "{layout:?}"
    );
    let last = QuickButton::Key(QuickKey::Keyboard(0x13));
    assert!(layout.buttons.iter().all(|&(b, _)| b != last));
    for &(button, at) in &layout.buttons {
        assert!(at.x >= strip.x && at.x + signed(at.width) <= strip.x + signed(strip.width));
        assert!(at.height >= 44, "{button:?}");
    }
    let (x, y) = button_at(&layout, QuickButton::Messages);
    bar.press(1, x, y, &layout);
    bar.moved(1, x - 20, y, &layout);
    bar.moved(1, x - 600, y, &layout);
    assert_eq!(bar.release(1, &layout), Some(QuickRelease::Taken));
    let scrolled = bar.layout(390, 844, 1.0, 1.0);
    assert!(
        scrolled.buttons.iter().any(|&(b, _)| b == last),
        "{scrolled:?}"
    );
    // Closing and opening starts the row again.
    bar.set_expanded(false);
    bar.set_expanded(true);
    assert_eq!(bar.layout(390, 844, 1.0, 1.0), layout);
}

#[test]
fn the_mouse_lights_what_it_points_at() {
    let mut bar = QuickBar::new();
    bar.set_expanded(true);
    let layout = bar.layout(W, H, 1.0, 1.0);
    let at = button_at(&layout, QuickButton::Save);
    assert!(bar.hover(Some(at), &layout));
    assert!(
        !bar.hover(Some(at), &layout),
        "the same place changes nothing"
    );
    assert!(bar.hover(None, &layout));
}

#[test]
fn a_key_button_holds_its_key_while_the_finger_stays_down() {
    let mut bar = QuickBar::new();
    bar.set_game_keys(vec![QuickKey::Keyboard(0x1E), QuickKey::PadButton(5)]);
    bar.set_expanded(true);
    let layout = bar.layout(W, H, 1.0, 1.0);
    let revision = bar.revision();

    let (x, y) = button_at(&layout, QuickButton::Key(QuickKey::Ctrl));
    assert_eq!(
        bar.press(7, x, y, &layout),
        Some(QuickHit::Button(QuickButton::Key(QuickKey::Ctrl)))
    );
    assert!(bar.revision() != revision, "the button lights");
    let (x, y) = button_at(&layout, QuickButton::Key(QuickKey::Sub));
    bar.press(8, x, y, &layout);
    let (x, y) = button_at(&layout, QuickButton::Key(QuickKey::PadButton(5)));
    bar.press(9, x, y, &layout);
    let input = bar.input();
    assert!(input.keys.is_held(0x1D), "Left Ctrl");
    assert!(input.sub && input.keys.is_held(0x2A), "Sub and Left Shift");
    assert_eq!(input.pad_buttons, 1 << 4);

    assert!(bar.release(7, &layout).is_some());
    assert!(!bar.input().keys.is_held(0x1D));
    assert!(bar.input().sub);
    bar.release_all();
    assert_eq!(bar.input(), InputSnapshot::default());
    assert!(!bar.is_touched());
}

#[test]
fn settings_and_fast_forward_are_reported_and_hold_nothing() {
    let mut bar = QuickBar::new();
    bar.set_expanded(true);
    let layout = bar.layout(W, H, 1.0, 1.0);
    for button in [QuickButton::Settings, QuickButton::FastForward] {
        let (x, y) = button_at(&layout, button);
        assert_eq!(bar.press(1, x, y, &layout), Some(QuickHit::Button(button)));
        assert_eq!(bar.input(), InputSnapshot::default());
        assert!(bar.release(1, &layout).is_some());
    }
}

#[test]
fn the_game_keys_leave_out_ctrl_sub_and_repeats_and_stop_at_four() {
    let mut bar = QuickBar::new();
    bar.set_game_keys(vec![
        QuickKey::Ctrl,
        QuickKey::Sub,
        QuickKey::Keyboard(0x1E),
        QuickKey::Keyboard(0x1E),
        QuickKey::Keyboard(0x1F),
        QuickKey::PadButton(4),
        QuickKey::PadButton(6),
        QuickKey::PadButton(7),
    ]);
    assert_eq!(
        bar.game_keys(),
        [
            QuickKey::Keyboard(0x1E),
            QuickKey::Keyboard(0x1F),
            QuickKey::PadButton(4),
            QuickKey::PadButton(6),
        ]
    );
    assert_eq!(bar.buttons().len(), 10);
    let revision = bar.revision();
    bar.set_game_keys(bar.game_keys().to_vec());
    assert_eq!(bar.revision(), revision, "the same keys change nothing");
}

#[test]
fn the_picture_is_blended_only_inside_the_island_and_lights_fast_forward() {
    let mut bar = QuickBar::new();
    bar.set_expanded(true);
    let layout = bar.layout(W, H, 1.0, 1.0);
    let stamp = |fast_forward: bool, bar: &QuickBar| QuickBarStamp {
        window: (W, H),
        scale: 1.0f32.to_bits(),
        fast_forward,
        revision: bar.revision(),
        font: 0,
    };
    let mut pixels = vec![Color::TRANSPARENT; (W * H) as usize];
    bar.blend_onto(&mut pixels, W, &layout, stamp(false, &bar), None);
    let mut lit = vec![Color::TRANSPARENT; (W * H) as usize];
    bar.blend_onto(&mut lit, W, &layout, stamp(true, &bar), None);
    assert!(lit != pixels, "the Fast-Forward action lights");
    for (index, (&a, &b)) in pixels.iter().zip(&lit).enumerate() {
        let index = u32::try_from(index).unwrap_or(u32::MAX);
        let (x, y) = (index % W, index / W);
        let inside = contains(layout.bounds, x as i32, y as i32);
        assert!(
            inside || (a == Color::TRANSPARENT && b == Color::TRANSPARENT),
            "{x},{y}"
        );
    }
}

fn ui_face() -> FontFace {
    FontFace::from_vec(wolf_render::test_font::synthetic_font("Test Sans"), 0).unwrap()
}

/// The island's picture blended alone over a clear layer, at `scale`.
fn picture(bar: &mut QuickBar, scale: f32, font: Option<&FontFace>, generation: u64) -> Vec<Color> {
    let layout = bar.layout(W, H, scale, scale);
    let stamp = QuickBarStamp {
        window: (W, H),
        scale: scale.to_bits(),
        fast_forward: false,
        revision: bar.revision(),
        font: generation,
    };
    let mut pixels = vec![Color::TRANSPARENT; (W * H) as usize];
    bar.blend_onto(&mut pixels, W, &layout, stamp, font);
    pixels
}

/// The rows and columns of `bounds` with label ink: the near-white pixels of the label color.
fn label_ink(pixels: &[Color], bounds: HudBounds) -> Vec<(i32, i32)> {
    let mut ink = Vec::new();
    for y in bounds.y..bounds.y + signed(bounds.height) {
        for x in bounds.x..bounds.x + signed(bounds.width) {
            let p = pixels[y as usize * W as usize + x as usize];
            if p.r > 160 && p.g > 160 && p.b > 160 {
                ink.push((x, y));
            }
        }
    }
    ink
}

/// An open island with the game key `W`, a label the test face has the glyph of.
fn open_bar() -> QuickBar {
    let mut bar = QuickBar::new();
    bar.set_game_keys(vec![QuickKey::Keyboard(0x11)]);
    bar.set_expanded(true);
    bar
}

#[test]
fn a_face_draws_the_labels_smooth_and_centred_in_their_buttons() {
    let face = ui_face();
    let key = QuickButton::Key(QuickKey::Keyboard(0x11));
    assert_eq!(key.label(), "W");
    assert!(face.has_glyph('W') && !face.has_glyph('S'));
    let mut bar = open_bar();
    let scale = 2.0;
    let layout = bar.layout(W, H, scale, scale);
    assert_eq!(layout.label_px, 22, "11 logical pixels at 2x");
    let bounds_of = |button: QuickButton| {
        layout
            .buttons
            .iter()
            .find(|(b, _)| *b == button)
            .map(|&(_, bounds)| bounds)
            .unwrap()
    };
    let button = bounds_of(key);
    let smooth = picture(&mut bar, scale, Some(&face), 1);
    let ink = label_ink(&smooth, button);
    assert!(!ink.is_empty(), "the label is drawn");
    // The face's `W` is a box 700 units of the em wide and tall: about 18 x 18 pixels at 26 px.
    let (left, right) = (
        ink.iter().map(|p| p.0).min().unwrap(),
        ink.iter().map(|p| p.0).max().unwrap(),
    );
    let (top, bottom) = (
        ink.iter().map(|p| p.1).min().unwrap(),
        ink.iter().map(|p| p.1).max().unwrap(),
    );
    assert!((8..=20).contains(&(right - left + 1)), "{left}..{right}");
    assert!((8..=20).contains(&(bottom - top + 1)), "{top}..{bottom}");
    // Centred: as far from either side of the button, to a pixel or two, and inside it.
    let margins = (
        left - button.x,
        button.x + signed(button.width) - 1 - right,
        top - button.y,
        button.y + signed(button.height) - 1 - bottom,
    );
    assert!((margins.0 - margins.1).abs() <= 2, "{margins:?}");
    assert!(margins.2 > 0 && margins.3 > 0, "inside: {margins:?}");
    // A label the face lacks a glyph of (`SET`) keeps the built-in font, as without a face.
    let settings = bounds_of(QuickButton::Settings);
    assert_eq!(
        label_ink(&smooth, settings),
        label_ink(&picture(&mut open_bar(), scale, None, 0), settings),
    );
}

#[test]
fn a_new_face_draws_the_picture_again() {
    let face = ui_face();
    let mut bar = open_bar();
    let plain = picture(&mut bar, 2.0, None, 0);
    // The same stamp keeps the picture made for it, whatever face is handed over.
    assert_eq!(picture(&mut bar, 2.0, Some(&face), 0), plain);
    // A new generation of the owner's face makes it again.
    let smooth = picture(&mut bar, 2.0, Some(&face), 1);
    assert!(smooth != plain, "the labels are drawn in the face");
    assert_eq!(picture(&mut bar, 2.0, None, 2), plain, "and back");
}

#[test]
fn a_row_that_scrolls_fades_at_each_edge_that_holds_more() {
    // A phone held upright, 390 logical pixels across, with four extra keys.
    let (w, h, scale) = (780_u32, 1688_u32, 2.0_f32);
    let mut bar = QuickBar::new();
    bar.set_game_keys((0x10..0x14).map(QuickKey::Keyboard).collect());
    bar.set_expanded(true);
    // The whitest pixel within `reach` columns of the strip's left and right edges.
    let edges = |bar: &QuickBar, reach: u32| {
        let layout = bar.layout(w, h, scale, scale);
        let bounds = layout.bounds;
        let mut image = vec![Color::TRANSPARENT; (bounds.width * bounds.height) as usize];
        let mut canvas = OverlayCanvas::from_slice(bounds.width, bounds.height, &mut image);
        bar.draw(&mut canvas, &layout, false, (bounds.x, bounds.y));
        // Below the rounded corners' rim and above the grip, where only the row draws.
        let rows = (16 * bounds.width)..(120 * bounds.width);
        let whitest = |columns: std::ops::Range<u32>| {
            rows.clone()
                .filter(|at| columns.contains(&(at % bounds.width)))
                .map(|at| {
                    let pixel = image[at as usize];
                    u32::from(pixel.g) * u32::from(pixel.a) / 255
                })
                .max()
                .unwrap_or(0)
        };
        // The rim is one pixel wide.
        (
            whitest(1..1 + reach),
            whitest(bounds.width - 1 - reach..bounds.width - 1),
        )
    };
    let layout = bar.layout(w, h, scale, scale);
    assert!(layout.max_scroll > 0, "the row does not fit");

    let (left, right) = edges(&bar, 8);
    assert!(right < 100, "faded out at the edge: {right}");
    let (_, near_right) = edges(&bar, 64);
    assert!(near_right > 100, "and the next one peeks in: {near_right}");
    assert!(left < 100, "only panel at the start: {left}");
    let (near_left, _) = edges(&bar, 64);
    assert!(
        near_left > 200,
        "nothing before the first, so no fade: {near_left}"
    );

    // Scrolled to the end, the other edge holds more.
    let strip = bar.layout(w, h, scale, scale).strip.expect("open");
    let (x, y) = center(strip);
    bar.press(1, x, y, &layout);
    bar.moved(1, x - 4000, y, &layout);
    bar.release(1, &layout);
    let (left, _) = edges(&bar, 8);
    assert!(left < 100, "faded out at the edge: {left}");
    // The last one is a lone letter, half a button in from the edge.
    let (near_left, near_right) = edges(&bar, 96);
    assert!(
        near_left > 100 && near_right > 200,
        "{near_left} {near_right}"
    );
}

#[test]
fn the_default_sub_label_follows_the_menus_language_and_a_key_name_does_not() {
    wolf_text::set_language_on_this_thread(Some(wolf_text::Language::Japanese));
    assert_eq!(QuickButton::Key(QuickKey::Sub).label(), "\u{30b5}\u{30d6}");
    assert_eq!(QuickButton::Key(QuickKey::PadButton(4)).label(), "P4");
    wolf_text::set_language_on_this_thread(Some(wolf_text::Language::English));
    assert_eq!(QuickButton::Key(QuickKey::Sub).label(), "SUB");
}
