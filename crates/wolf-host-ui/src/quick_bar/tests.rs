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

#[test]
fn a_closed_pill_is_a_handle_on_the_right_edge_or_the_left_one() {
    let bar = QuickBar::new();
    let right = bar.layout(W, H, 2.0, false);
    assert_eq!(right.handle.width, 48);
    assert_eq!(right.handle.height, 112);
    assert_eq!(right.handle.x + signed(right.handle.width), signed(W));
    assert_eq!(right.handle.y, (signed(H) - 112) / 2);
    assert_eq!(right.bounds, right.handle);
    assert!(right.buttons.is_empty() && right.strip.is_none());
    let left = bar.layout(W, H, 2.0, true);
    assert_eq!(left.handle.x, 0);
    // A scale that makes no sense is taken as 1.
    assert_eq!(bar.layout(W, H, f32::NAN, false).handle.width, 24);
}

#[test]
fn the_handle_opens_and_closes_the_strip_beside_it() {
    let mut bar = QuickBar::new();
    let closed = bar.layout(W, H, 1.0, false);
    let (x, y) = center(closed.handle);
    assert_eq!(bar.press(1, x, y, &closed), Some(QuickHit::Handle));
    assert!(bar.release(1));
    assert!(bar.is_expanded());
    let open = bar.layout(W, H, 1.0, false);
    let strip = open.strip.expect("the strip is open");
    assert!(
        strip.x + signed(strip.width) <= open.handle.x,
        "left of the handle"
    );
    assert_eq!(
        open.buttons.iter().map(|(b, _)| *b).collect::<Vec<_>>(),
        bar.buttons()
    );
    assert_eq!(bar.press(2, x, y, &open), Some(QuickHit::Handle));
    assert!(!bar.is_expanded());
    // A press off the pill is the game's.
    assert_eq!(bar.press(3, 10, 10, &open), None);
    assert!(!bar.release(3));

    let mut left = QuickBar::new();
    left.set_expanded(true);
    let open = left.layout(W, H, 1.0, true);
    let strip = open.strip.unwrap();
    assert!(
        strip.x >= open.handle.x + signed(open.handle.width),
        "right of it"
    );
}

#[test]
fn a_key_button_holds_its_key_while_the_finger_stays_down() {
    let mut bar = QuickBar::new();
    bar.set_game_keys(vec![QuickKey::Keyboard(0x1E), QuickKey::PadButton(5)]);
    bar.set_expanded(true);
    let layout = bar.layout(W, H, 1.0, false);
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

    assert!(bar.release(7));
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
    let layout = bar.layout(W, H, 1.0, false);
    for button in [QuickButton::Settings, QuickButton::FastForward] {
        let (x, y) = button_at(&layout, button);
        assert_eq!(bar.press(1, x, y, &layout), Some(QuickHit::Button(button)));
        assert_eq!(bar.input(), InputSnapshot::default());
        assert!(bar.release(1));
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
    assert_eq!(bar.buttons().len(), 8);
    let revision = bar.revision();
    bar.set_game_keys(bar.game_keys().to_vec());
    assert_eq!(bar.revision(), revision, "the same keys change nothing");
}

#[test]
fn a_strip_too_tall_for_the_window_wraps_into_columns() {
    let mut bar = QuickBar::new();
    bar.set_game_keys((0x10..0x14).map(QuickKey::Keyboard).collect());
    bar.set_expanded(true);
    let layout = bar.layout(800, 200, 1.0, false);
    let strip = layout.strip.unwrap();
    assert!(strip.height <= 200 && strip.width > 60, "{strip:?}");
    for &(_, at) in &layout.buttons {
        assert!(at.x >= strip.x && at.x + signed(at.width) <= strip.x + signed(strip.width));
        assert!(at.y >= strip.y && at.y + signed(at.height) <= strip.y + signed(strip.height));
    }
    // The buttons do not overlap.
    for (i, &(_, a)) in layout.buttons.iter().enumerate() {
        for &(_, b) in layout.buttons.iter().skip(i + 1) {
            let apart = a.x + signed(a.width) <= b.x
                || b.x + signed(b.width) <= a.x
                || a.y + signed(a.height) <= b.y
                || b.y + signed(b.height) <= a.y;
            assert!(apart, "{a:?} {b:?}");
        }
    }
}

#[test]
fn the_picture_is_blended_only_inside_the_pill_and_lights_fast_forward() {
    let mut bar = QuickBar::new();
    bar.set_expanded(true);
    let layout = bar.layout(W, H, 1.0, false);
    let stamp = |fast_forward: bool, bar: &QuickBar| QuickBarStamp {
        window: (W, H),
        scale: 1.0f32.to_bits(),
        left_handed: false,
        fast_forward,
        revision: bar.revision(),
    };
    let mut pixels = vec![Color::TRANSPARENT; (W * H) as usize];
    bar.blend_onto(&mut pixels, W, &layout, stamp(false, &bar));
    let at = |pixels: &[Color], (x, y): (i32, i32)| pixels[y as usize * W as usize + x as usize];
    assert_eq!(at(&pixels, (0, 0)), Color::TRANSPARENT, "outside the pill");
    assert!(at(&pixels, center(layout.handle)).a > 0, "the handle");
    let ff = button_at(&layout, QuickButton::FastForward);
    let ff_corner = (ff.0 - 20, ff.1 - 12);
    let unlit = at(&pixels, ff_corner);

    let mut lit = vec![Color::TRANSPARENT; (W * H) as usize];
    bar.blend_onto(&mut lit, W, &layout, stamp(true, &bar));
    assert!(
        at(&lit, ff_corner) != unlit,
        "the Fast-Forward button lights"
    );
}
