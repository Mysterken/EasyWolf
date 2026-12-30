use super::*;
use pretty_assertions::assert_eq;

const W: u32 = 1200;
const H: u32 = 540;
const BACKDROP: u32 = 0x0020_4060;

fn canvas_pixels() -> Vec<u32> {
    vec![BACKDROP; (W * H) as usize]
}

fn at(pixels: &[u32], x: f64, y: f64) -> u32 {
    pixels[usize::try_from(px(y)).unwrap() * W as usize + usize::try_from(px(x)).unwrap()]
}

fn drawn(tracker: &TouchTracker) -> Vec<u32> {
    let mut pixels = canvas_pixels();
    draw_hud(&mut pixels, W, H, tracker);
    pixels
}

/// A tracker whose directional control is `style`.
fn styled(style: DpadStyle) -> TouchTracker {
    use crate::input::PadOptions;
    let mut t = TouchTracker::new(W, H);
    t.set_options(PadOptions {
        style,
        ..PadOptions::default()
    });
    t
}

/// The backdrop under a button's glass at rest.
fn button_pane() -> u32 {
    blend_pixel(BACKDROP, DISC_FILL)
}

/// The backdrop under a held button's glass: its amber halo, then its amber fill.
fn lit_button() -> u32 {
    blend_pixel(blend_pixel(BACKDROP, AMBER_GLOW), AMBER_FILL)
}

/// The backdrop under an idle pane: the dark glass, then the light pane over it.
fn idle_pane() -> u32 {
    blend_pixel(blend_pixel(BACKDROP, IDLE_FILL), IDLE_INNER_FILL)
}

/// The backdrop under a held pane: the halo, then the lit glass.
fn held_pane() -> u32 {
    blend_pixel(blend_pixel(BACKDROP, HELD_GLOW), HELD_FILL)
}

#[test]
fn blending_mixes_toward_the_color() {
    assert_eq!(blend_pixel(0x0000_0000, [255, 255, 255, 255]), 0x00FF_FFFF);
    assert_eq!(blend_pixel(0x0012_3456, [255, 255, 255, 0]), 0x0012_3456);
    // Half white over black is mid gray, and the top byte stays zero.
    assert_eq!(blend_pixel(0, [255, 255, 255, 128]), 0x0080_8080);
    assert_eq!(blend_pixel(0x00FF_0000, [0, 0, 255, 255]), 0x0000_00FF);
    assert_eq!(blend_pixel(0x00FF_FFFF, [255, 255, 255, 45]), 0x00FF_FFFF);
}

#[test]
fn idle_buttons_are_a_faint_disc_with_a_thin_ring() {
    let t = TouchTracker::new(W, H);
    let pixels = drawn(&t);
    let c = t.layout().confirm;
    assert_eq!(at(&pixels, c.x + c.radius * 0.6, c.y), button_pane());
    assert!(
        at(&pixels, c.x + c.radius - 1.0, c.y) > button_pane(),
        "the ring"
    );
    // Far from every control the backdrop is untouched.
    assert_eq!(at(&pixels, f64::from(W) / 2.0, 10.0), BACKDROP);
    assert_eq!(at(&pixels, 0.0, 0.0), BACKDROP);
}

#[test]
fn a_held_button_lights_amber_and_glows() {
    let mut t = TouchTracker::new(W, H);
    let c = t.layout().cancel;
    let idle = drawn(&t);
    t.press(1, c.x, c.y);
    let held = drawn(&t);
    let beside = (c.x + c.radius * 0.6, c.y);
    assert_eq!(at(&held, beside.0, beside.1), lit_button());
    // Amber: red over blue.
    let lit = at(&held, beside.0, beside.1);
    assert!((lit >> 16) & 0xFF > lit & 0xFF, "{lit:#x}");
    // The halo reaches past the idle button's edge.
    let halo = (c.x + c.radius * 1.1, c.y);
    assert_eq!(at(&idle, halo.0, halo.1), BACKDROP);
    assert_eq!(at(&held, halo.0, halo.1), blend_pixel(BACKDROP, AMBER_GLOW));
    assert_eq!(at(&held, c.x + c.radius * 1.25, c.y), BACKDROP);
    // The other buttons are unchanged.
    let other = t.layout().dash;
    let probe = (other.x + other.radius * 0.6, other.y);
    assert_eq!(at(&held, probe.0, probe.1), at(&idle, probe.0, probe.1));
}

/// The pixels of the square around `c`, row by row.
fn around(pixels: &[u32], c: Circle) -> Vec<u32> {
    let reach = c.radius.floor();
    let mut square = Vec::new();
    let mut dy = -reach;
    while dy <= reach {
        let mut dx = -reach;
        while dx <= reach {
            square.push(at(pixels, c.x + dx, c.y + dy));
            dx += 1.0;
        }
        dy += 1.0;
    }
    square
}

#[test]
fn each_button_is_labeled_with_a_vector_glyph() {
    let t = TouchTracker::new(W, H);
    let pixels = drawn(&t);
    let ink = blend_pixel(button_pane(), INK);
    let mut glyphs = Vec::new();
    for control in TouchControl::BUTTONS {
        let c = t.layout().button(control).unwrap();
        let square = around(&pixels, c);
        let inked = square.iter().filter(|&&p| p == ink).count();
        assert!(inked > 20, "{control:?} has a label ({inked} pixels)");
        glyphs.push(square);
    }
    // Z, X, C and the arrow are four different shapes.
    for (i, a) in glyphs.iter().enumerate() {
        for b in &glyphs[i + 1..] {
            assert_ne!(a, b);
        }
    }
}

#[test]
fn the_glyphs_are_the_letters_and_the_arrow() {
    let t = TouchTracker::new(W, H);
    let pixels = drawn(&t);
    let ink = blend_pixel(button_pane(), INK);
    let lit = |control: TouchControl, u: f64, v: f64| {
        let c = t.layout().button(control).unwrap();
        // `u` and `v` in half heights of the glyph from the middle.
        let half = if control == TouchControl::Dash {
            0.355
        } else {
            0.29
        } * c.radius;
        let (x, y) = (c.x + u * half, c.y + v * half);
        let around = [(0.0, 0.0), (1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)];
        around
            .iter()
            .any(|(dx, dy)| at(&pixels, x + dx, y + dy) == ink)
    };
    // Z: top bar, bottom bar and the diagonal between, nothing on the left of the middle.
    assert!(lit(TouchControl::Confirm, 0.0, -0.8));
    assert!(lit(TouchControl::Confirm, 0.0, 0.8));
    assert!(lit(TouchControl::Confirm, 0.0, 0.0));
    assert!(!lit(TouchControl::Confirm, -0.6, 0.0));
    // X: both diagonals cross in the middle, the bars of the Z are not there.
    assert!(lit(TouchControl::Cancel, 0.0, 0.0));
    assert!(lit(TouchControl::Cancel, -0.55, -0.63));
    assert!(!lit(TouchControl::Cancel, 0.0, -0.8));
    // C: open to the right, closed to the left.
    assert!(lit(TouchControl::Sub, -0.85, 0.0));
    assert!(!lit(TouchControl::Sub, 0.85, 0.0));
    // The arrow points up: a head at the top, a shaft below, nothing at its sides.
    assert!(lit(TouchControl::Dash, 0.0, -0.95));
    assert!(lit(TouchControl::Dash, 0.0, 0.9));
    assert!(!lit(TouchControl::Dash, -0.85, 0.7));
}

#[test]
fn the_held_dpad_arm_lights_alone() {
    let mut t = styled(DpadStyle::Cross4Way);
    let d = t.layout().dpad;
    t.press(1, d.x + d.radius * 0.6, d.y);
    let pixels = drawn(&t);
    let inside = |direction| {
        let (x0, y0, x1, y1) = arm(&d, direction);
        at(&pixels, f64::from(x0 + x1) / 2.0, f64::from(y0 + y1) / 2.0)
    };
    assert_eq!(inside(Direction::Right), held_pane());
    for other in [Direction::Up, Direction::Down, Direction::Left] {
        assert_eq!(inside(other), idle_pane(), "{other:?}");
    }
}

#[test]
fn the_dpad_is_a_cross() {
    let t = styled(DpadStyle::Cross4Way);
    let pixels = drawn(&t);
    let d = t.layout().dpad;
    // Along an axis the arm is drawn; in the corner between arms it is not.
    assert_ne!(at(&pixels, d.x, d.y - d.radius * 0.6), BACKDROP);
    assert_eq!(
        at(&pixels, d.x + d.radius * 0.6, d.y + d.radius * 0.6),
        BACKDROP
    );
}

#[test]
fn the_dpad_arms_are_rounded_capsules_around_a_round_hub() {
    let t = styled(DpadStyle::Cross4Way);
    let pixels = drawn(&t);
    let d = t.layout().dpad;
    let half = d.radius * 0.25;
    // The corners of an arm's rectangle are cut away.
    for direction in [
        Direction::Up,
        Direction::Down,
        Direction::Left,
        Direction::Right,
    ] {
        let (x0, y0, x1, y1) = arm(&d, direction);
        for (cx, cy) in [(x0, y0), (x1 - 1, y0), (x0, y1 - 1), (x1 - 1, y1 - 1)] {
            assert_eq!(
                at(&pixels, f64::from(cx), f64::from(cy)),
                BACKDROP,
                "{direction:?} corner ({cx}, {cy})"
            );
        }
    }
    // The hub is a disc: filled at the middle, empty at the corner of its square.
    assert_ne!(at(&pixels, d.x, d.y), BACKDROP);
    assert_eq!(
        at(&pixels, d.x - half + 1.0, d.y - half + 1.0),
        BACKDROP,
        "the hub square's corner"
    );
}

#[test]
fn each_dpad_arm_has_a_chevron_at_its_tip() {
    let t = styled(DpadStyle::Cross4Way);
    let pixels = drawn(&t);
    let d = t.layout().dpad;
    let plain = idle_pane();
    let etched = |dx: f64, dy: f64| {
        let reach = d.radius * (0.78 + 0.085);
        at(&pixels, d.x + dx * reach, d.y + dy * reach)
    };
    for (name, value) in [
        ("up", etched(0.0, -1.0)),
        ("down", etched(0.0, 1.0)),
        ("left", etched(-1.0, 0.0)),
        ("right", etched(1.0, 0.0)),
    ] {
        assert!(value > plain, "{name}: {value:#x} against {plain:#x}");
    }
}

#[test]
fn a_held_arm_etches_its_chevron_in_the_held_border() {
    let mut t = styled(DpadStyle::Cross4Way);
    let d = t.layout().dpad;
    let reach = d.radius * (0.78 + 0.085);
    let idle = at(&drawn(&t), d.x + reach, d.y);
    t.press(1, d.x + d.radius * 0.6, d.y);
    let held = at(&drawn(&t), d.x + reach, d.y);
    assert!(held > idle, "{held:#x} against {idle:#x}");
}

#[test]
fn a_held_button_sinks_inward() {
    let mut t = TouchTracker::new(W, H);
    let c = t.layout().confirm;
    t.press(1, c.x, c.y);
    let held = drawn(&t);
    // It has sunk to 0.94 of its radius and shows only its halo where the idle rim was.
    assert_eq!(
        at(&held, c.x + c.radius - 0.5, c.y),
        blend_pixel(BACKDROP, AMBER_GLOW)
    );
    let rim = at(&held, c.x + c.radius * 0.94 - 1.0, c.y);
    assert!(rim > lit_button(), "the held rim is bright: {rim:#x}");
}

#[test]
fn smooth_shapes_blend_their_edge_pixels_by_coverage() {
    let mut pixels = vec![0u32; 24 * 24];
    let mut canvas = Canvas::new(&mut pixels, 24, 24).unwrap();
    canvas.disc(10.0, 10.0, 5.3, [255, 255, 255, 255], None);
    canvas.capsule((2, 16, 22, 22), [255, 255, 255, 255], None);
    let at = |x: usize, y: usize| pixels[y * 24 + x] & 0xFF;
    assert_eq!(at(10, 10), 0xFF, "inside");
    // The disc's rim pixel center is 5.5 from the middle: 30% covered.
    assert!((1..0xFF).contains(&at(15, 10)), "{:#x}", at(15, 10));
    assert_eq!(at(17, 10), 0, "outside");
    // The capsule's end is round: its corner is empty, its middle row full.
    assert_eq!(at(2, 16), 0);
    assert_eq!(at(12, 19), 0xFF);

    // A one pixel line centered between two rows lights both about half.
    let mut line = vec![0u32; 24 * 24];
    Canvas::new(&mut line, 24, 24).unwrap().line(
        (0.0, 14.0),
        (23.0, 14.0),
        1.0,
        [255, 255, 255, 255],
    );
    for y in [13, 14] {
        let lit = line[y * 24 + 12] & 0xFF;
        assert!((0x40..0xC0).contains(&lit), "row {y}: {lit:#x}");
    }
    assert_eq!(line[10 * 24 + 12] & 0xFF, 0);
}

#[test]
fn a_hidden_gamepad_draws_nothing() {
    let mut t = TouchTracker::new(W, H);
    t.set_enabled(false);
    assert_eq!(drawn(&t), canvas_pixels());
}

#[test]
fn only_the_gamepad_changes() {
    let t = TouchTracker::new(W, H);
    let pixels = drawn(&t);
    let l = t.layout();
    let reach = |c: &Circle| c.radius * 1.2;
    let near_control = |x: f64, y: f64| {
        (x - l.dpad.x).abs().max((y - l.dpad.y).abs()) <= l.dpad.radius + 2.0
            || TouchControl::BUTTONS.iter().any(|&control| {
                let c = l.button(control).unwrap();
                (x - c.x).hypot(y - c.y) <= reach(&c)
            })
    };
    for y in 0..H {
        for x in 0..W {
            if pixels[(y * W + x) as usize] != BACKDROP {
                assert!(near_control(f64::from(x), f64::from(y)), "({x}, {y})");
            }
        }
    }
}

#[test]
fn a_short_or_oversized_buffer_is_safe() {
    let t = TouchTracker::new(W, H);
    let mut short = vec![BACKDROP; 10];
    draw_hud(&mut short, W, H, &t);
    assert_eq!(short, vec![BACKDROP; 10]);
    draw_hud(&mut [], 0, 0, &t);
    // Drawing a layout made for another size clips instead of panicking.
    let mut small = vec![BACKDROP; 100 * 50];
    draw_hud(&mut small, 100, 50, &TouchTracker::new(W, H));
}

#[test]
fn the_opacity_setting_scales_every_alpha() {
    use crate::input::PadOptions;
    let at_opacity = |opacity: f32| {
        let mut t = TouchTracker::new(W, H);
        t.set_options(PadOptions {
            opacity,
            ..PadOptions::default()
        });
        let c = t.layout().confirm;
        let pixels = drawn(&t);
        at(&pixels, c.x + c.radius * 0.6, c.y)
    };
    // The default opacity is the look the gamepad always had.
    assert_eq!(at_opacity(0.5), button_pane());
    // Fully opaque doubles the fills' alphas, a tenth is a fifth of them.
    let alpha = |factor: f32| {
        let scaled = |rgba: [u8; 4]| {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let a = (f32::from(rgba[3]) * factor).round() as u8;
            [rgba[0], rgba[1], rgba[2], a]
        };
        blend_pixel(BACKDROP, scaled(DISC_FILL))
    };
    assert_eq!(at_opacity(1.0), alpha(2.0));
    assert_eq!(at_opacity(0.1), alpha(0.2));
    // The disc is darker than the backdrop, so more of it is darker.
    assert!(at_opacity(1.0) < at_opacity(0.5));
    assert!(at_opacity(0.5) < at_opacity(0.1));
    // Alpha never passes opaque, whatever the factor.
    let mut canvas_pixels = vec![0u32; 4];
    let mut canvas = Canvas::new(&mut canvas_pixels, 2, 2)
        .unwrap()
        .with_alpha(50.0);
    canvas.blend(0, 0, [255, 255, 255, 200]);
    assert_eq!(canvas_pixels[0], 0x00FF_FFFF);
    // A factor that is no number leaves the colors alone.
    let mut canvas = Canvas::new(&mut canvas_pixels, 2, 2)
        .unwrap()
        .with_alpha(f32::NAN);
    canvas.blend(1, 0, [255, 255, 255, 128]);
    assert_eq!(canvas_pixels[1], 0x0080_8080);
}

#[test]
fn an_off_layout_draws_nothing() {
    use crate::input::PadOptions;
    use wolf_host::PadLayout;
    let mut t = TouchTracker::new(W, H);
    t.set_options(PadOptions {
        layout: PadLayout::Off,
        ..PadOptions::default()
    });
    assert_eq!(drawn(&t), canvas_pixels());
}

#[test]
fn a_smaller_pad_scale_draws_a_smaller_pad() {
    use crate::input::PadOptions;
    let blank = canvas_pixels();
    let drawn_with = |scale| {
        let mut t = TouchTracker::new(W, H);
        t.set_options(PadOptions {
            scale,
            ..PadOptions::default()
        });
        drawn(&t)
    };
    let touched = |pixels: &[u32]| pixels.iter().zip(&blank).filter(|(a, b)| a != b).count();
    let brightest = |pixels: &[u32]| pixels.iter().map(|p| p & 0xFF).max().unwrap_or(0);
    let classic = drawn_with(1.0);
    let small = drawn_with(0.6);
    assert!(touched(&small) > 0, "the small pad is drawn");
    assert!(
        touched(&small) < touched(&classic) / 2,
        "{} against {}",
        touched(&small),
        touched(&classic)
    );
    assert!(brightest(&small) <= brightest(&classic));
}

const STYLES: [DpadStyle; 4] = [
    DpadStyle::Cross4Way,
    DpadStyle::Octagon8Way,
    DpadStyle::Joystick,
    DpadStyle::DynamicJoystick,
];

/// The tracker of `style` with a finger `degrees` clockwise from the right of the pad's
/// middle, `fraction` of its radius out.
fn touched(style: DpadStyle, degrees: f64, fraction: f64) -> TouchTracker {
    let mut t = styled(style);
    let d = t.layout().dpad;
    let angle = degrees.to_radians();
    t.press(
        1,
        d.x + angle.cos() * d.radius * fraction,
        d.y + angle.sin() * d.radius * fraction,
    );
    t
}

/// The pad's pixels in a square around its middle.
fn pad_square(pixels: &[u32], t: &TouchTracker) -> Vec<u32> {
    around(pixels, t.layout().dpad)
}

#[test]
fn dynamic_joystick_is_hidden_at_rest_and_keeps_the_buttons() {
    let t = styled(DpadStyle::DynamicJoystick);
    let pixels = drawn(&t);
    let d = t.layout().dpad;
    assert!(
        pad_square(&pixels, &t).iter().all(|&p| p == BACKDROP),
        "nothing where the pad rests"
    );
    assert_eq!(at(&pixels, d.x, d.y), BACKDROP);
    for control in TouchControl::BUTTONS {
        let c = t.layout().button(control).unwrap();
        assert!(
            around(&pixels, c).iter().any(|&p| p != BACKDROP),
            "{control:?} is drawn"
        );
    }
}

#[test]
fn dynamic_joystick_appears_under_the_finger_and_goes_on_release() {
    let mut t = styled(DpadStyle::DynamicJoystick);
    let rest = t.layout().dpad;
    let resting = drawn(&t);
    t.press(1, rest.x, rest.y);
    let held = drawn(&t);
    assert_ne!(
        held, resting,
        "a finger in the directional half shows the joystick"
    );
    let d = t.layout().dpad;
    assert!(
        around(&held, d).iter().any(|&p| p != BACKDROP),
        "the joystick is drawn where the finger landed"
    );
    t.release(1);
    assert_eq!(drawn(&t), resting, "the joystick leaves with the finger");
}

#[test]
fn each_style_draws_its_own_control() {
    let looks: Vec<Vec<u32>> = STYLES
        .iter()
        .map(|&style| {
            let t = styled(style);
            pad_square(&drawn(&t), &t)
        })
        .collect();
    for (i, a) in looks.iter().enumerate() {
        for b in &looks[i + 1..] {
            assert_ne!(a, b);
        }
    }
    // The round pads and the joystick fill the corners the cross leaves empty.
    let corner = |style: DpadStyle, scale: f64| {
        let t = styled(style);
        let d = t.layout().dpad;
        let spot = d.radius * scale;
        at(&drawn(&t), d.x + spot, d.y + spot)
    };
    assert_eq!(corner(DpadStyle::Cross4Way, 0.6), BACKDROP);
    for style in [
        DpadStyle::Automatic,
        DpadStyle::Octagon8Way,
        DpadStyle::Joystick,
    ] {
        assert_ne!(corner(style, 0.6), BACKDROP, "{style:?}");
        assert_eq!(corner(style, 0.73), BACKDROP, "{style:?}");
    }
}

#[test]
fn the_round_pad_lights_a_quarter_of_its_ring_toward_what_is_held() {
    for style in [DpadStyle::Automatic, DpadStyle::Octagon8Way] {
        let idle = drawn(&styled(style));
        let t = touched(style, 0.0, 0.8);
        let held = drawn(&t);
        let d = t.layout().dpad;
        let probe = |pixels: &[u32], degrees: f64, reach: f64| {
            let angle = f64::to_radians(degrees);
            at(
                pixels,
                d.x + angle.cos() * d.radius * reach,
                d.y + angle.sin() * d.radius * reach,
            )
        };
        let rim = 1.0 - 1.5 / d.radius;
        // The arc and the wedge: within 45 degrees of the held direction and nowhere else.
        for degrees in [-40.0, 0.0, 40.0] {
            assert_eq!(probe(&held, degrees, rim), 0x00F5_B942, "{degrees}");
            assert_ne!(probe(&held, degrees, 0.5), probe(&idle, degrees, 0.5));
        }
        for degrees in [60.0, 90.0, 180.0, 270.0] {
            assert_eq!(probe(&held, degrees, rim), probe(&idle, degrees, rim));
            assert_eq!(probe(&held, degrees, 0.5), probe(&idle, degrees, 0.5));
        }
    }
}

#[test]
fn only_the_eight_way_pad_has_dots_for_the_diagonals() {
    let pane = blend_pixel(BACKDROP, DISC_FILL);
    for (style, dots) in [
        (DpadStyle::Automatic, false),
        (DpadStyle::Octagon8Way, true),
    ] {
        let t = styled(style);
        let pixels = drawn(&t);
        let d = t.layout().dpad;
        let marked = |degrees: f64, reach: f64| {
            let angle = f64::to_radians(degrees);
            at(
                &pixels,
                d.x + angle.cos() * d.radius * reach,
                d.y + angle.sin() * d.radius * reach,
            )
        };
        for degrees in [0.0, 90.0, 180.0, 270.0] {
            assert!(marked(degrees, 0.857) > pane, "chevron at {degrees}");
        }
        for degrees in [45.0, 135.0, 225.0, 315.0] {
            assert_eq!(marked(degrees, 0.771) > pane, dots, "{style:?} {degrees}");
            assert_eq!(marked(degrees + 10.0, 0.771), pane, "beside {degrees}");
        }
    }
}

#[test]
fn a_diagonal_lights_the_quarter_between_two_cardinals_and_its_dot() {
    let t = touched(DpadStyle::Octagon8Way, 135.0, 0.8);
    let idle = drawn(&styled(DpadStyle::Octagon8Way));
    let held = drawn(&t);
    let d = t.layout().dpad;
    let probe = |pixels: &[u32], degrees: f64, reach: f64| {
        let angle = f64::to_radians(degrees);
        at(
            pixels,
            d.x + angle.cos() * d.radius * reach,
            d.y + angle.sin() * d.radius * reach,
        )
    };
    for degrees in [100.0, 135.0, 170.0] {
        assert_ne!(probe(&held, degrees, 0.5), probe(&idle, degrees, 0.5));
    }
    for degrees in [80.0, 190.0] {
        assert_eq!(probe(&held, degrees, 0.5), probe(&idle, degrees, 0.5));
    }
    assert_eq!(probe(&held, 135.0, 0.771), 0x00F5_B942);
}

#[test]
fn the_joystick_knob_follows_the_finger_and_lights_up() {
    let rest = styled(DpadStyle::Joystick);
    let d = rest.layout().dpad;
    let at_rest = drawn(&rest);
    let knob = d.radius * KNOB;
    // At rest the knob is in the middle: its glass fills the base around the dead zone ring.
    let inside_knob = |pixels: &[u32], x: f64, y: f64| at(pixels, x, y);
    let rest_spot = inside_knob(&at_rest, d.x + knob * 0.5, d.y + knob * 0.5);
    // The finger pulls it right and a little down.
    let mut pulled = styled(DpadStyle::Joystick);
    pulled.press(1, d.x + d.radius * 0.5, d.y);
    let after = drawn(&pulled);
    let (kx, ky) = (d.x + d.radius * 0.5, d.y);
    // Its middle is now lit glass; the old spot has only the base.
    assert!(inside_knob(&after, kx + knob * 0.3, ky + knob * 0.5) > rest_spot);
    assert_ne!(
        inside_knob(&after, d.x - knob * 0.5, d.y + knob * 0.5),
        rest_spot
    );
    // A finger past the rim pulls the knob to the rim and no farther.
    let mut far = styled(DpadStyle::Joystick);
    far.press(1, d.x + d.radius * 0.5, d.y);
    far.moved(1, d.x + d.radius * 5.0, d.y);
    let after_far = drawn(&far);
    let rim_knob = (d.x + d.radius, d.y);
    assert!(inside_knob(&after_far, rim_knob.0, rim_knob.1 + knob * 0.5) > BACKDROP);
    assert_eq!(
        at(&after_far, d.x + d.radius * (1.0 + KNOB * 1.4), d.y),
        BACKDROP,
        "beyond the knob's halo"
    );
}

#[test]
fn the_joystick_base_has_a_ring_at_the_dead_zone() {
    let t = styled(DpadStyle::Joystick);
    let d = t.layout().dpad;
    let pixels = drawn(&t);
    // The knob covers the ring's inside; read the ring where the knob is not: the ring is at
    // 0.15 of the radius, well inside the knob (0.38), so its trace is under the knob's
    // glass. Pulled aside, the base shows it.
    let mut pulled = styled(DpadStyle::Joystick);
    pulled.press(1, d.x - d.radius * 0.9, d.y);
    let after = drawn(&pulled);
    let ring = (0..6)
        .map(|i| {
            at(
                &after,
                d.x + d.radius * DEAD_ZONE_RING + f64::from(i) * 0.3 - 1.0,
                d.y,
            )
        })
        .max()
        .unwrap();
    let base = at(&after, d.x + d.radius * 0.6, d.y);
    assert!(ring > base, "{ring:#x} against {base:#x}");
    assert_ne!(pixels, after);
}

const DEAD_ZONE_RING: f64 = crate::input::DEAD_ZONE;

#[test]
fn every_style_stays_inside_its_screen_area_and_the_gpu_regions() {
    use crate::gpu_layout::hud_regions;
    for style in STYLES {
        for held in [
            None,
            Some((0.0, 0.8)),
            Some((135.0, 0.8)),
            Some((300.0, 6.0)),
        ] {
            let mut t = styled(style);
            let d = t.layout().dpad;
            if let Some((degrees, fraction)) = held {
                let angle = f64::to_radians(degrees);
                // Lands on the pad, then drags to where it is going.
                t.press(1, d.x + d.radius * 0.5, d.y);
                t.moved(
                    1,
                    d.x + angle.cos() * d.radius * fraction,
                    d.y + angle.sin() * d.radius * fraction,
                );
            }
            let pixels = drawn(&t);
            let regions: Vec<_> = hud_regions(t.layout(), (W, H))
                .into_iter()
                .flatten()
                .collect();
            for y in 0..H {
                for x in 0..W {
                    if pixels[(y * W + x) as usize] != BACKDROP {
                        assert!(
                            regions.iter().any(|r| r.contains(x, y)),
                            "{style:?} {held:?}: ({x}, {y}) is outside the regions"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn every_style_draws_safely_on_odd_buffers() {
    for style in STYLES {
        let t = touched(style, 200.0, 0.9);
        let mut short = vec![BACKDROP; 10];
        draw_hud(&mut short, W, H, &t);
        assert_eq!(short, vec![BACKDROP; 10]);
        draw_hud(&mut [], 0, 0, &t);
        // A layout for another size clips instead of panicking.
        let mut small = vec![BACKDROP; 100 * 50];
        draw_hud(&mut small, 100, 50, &t);
        let mut thin = vec![BACKDROP; 3 * 400];
        draw_hud(&mut thin, 3, 400, &t);
    }
}

#[test]
fn strokes_that_cross_are_painted_once() {
    let mut pixels = vec![0u32; 24 * 24];
    Canvas::new(&mut pixels, 24, 24).unwrap().strokes(
        &[((2.0, 2.0), (22.0, 22.0)), ((22.0, 2.0), (2.0, 22.0))],
        3.0,
        [255, 255, 255, 128],
    );
    // The crossing is as bright as the arms, not blended twice.
    let arm = pixels[6 * 24 + 6] & 0xFF;
    let crossing = pixels[12 * 24 + 12] & 0xFF;
    assert_eq!(arm, crossing);
    assert_eq!(arm, 0x80);
}

/// One control of the player's own layout, drawn alone.
fn custom_control(item: &crate::input::PadItem, held: bool) -> Vec<u32> {
    let mut pixels = canvas_pixels();
    let view = custom::ItemView {
        item: item.clone(),
        active: held,
        alpha: 1.0,
        dpad: DpadView::default(),
    };
    let mut canvas = Canvas::new(&mut pixels, W, H).unwrap();
    custom::draw_item(&mut canvas, &view, DpadStyle::Automatic);
    pixels
}

/// The button of `spec`, placed on the screen.
fn placed(
    target: wolf_host::custom_controls::ControlTarget,
    label: &str,
    shape: wolf_host::custom_controls::ButtonShape,
) -> crate::input::PadItem {
    use wolf_host::custom_controls::{
        AnchorCorner, ButtonBehavior, TouchControlKind, TouchControlSpec,
    };
    let kind = TouchControlKind::Button {
        target,
        behavior: ButtonBehavior::Momentary,
        label: label.to_owned(),
        shape,
    };
    let spec = TouchControlSpec::new(1, kind, AnchorCorner::Center, 0.0, 0.0);
    crate::input::place(&spec, (W, H), &crate::input::PadOptions::default())
}

/// The pixels that are not the same in `a` and `b`.
fn differing(a: &[u32], b: &[u32]) -> usize {
    a.iter().zip(b).filter(|(a, b)| a != b).count()
}

/// What `controls.toml` held in 0.1.0: the default labels are words.
#[test]
fn a_layout_saved_with_the_old_default_labels_shows_the_pad_glyphs() {
    let mut text = String::from("version = 1\n[touch]\n");
    let saved = [
        ("confirm", "OK", Glyph::Z),
        ("cancel", "Back", Glyph::X),
        ("sub", "Sub", Glyph::C),
        ("dash", "Dash", Glyph::Shift),
        ("p4", "P4", Glyph::Y),
    ];
    for (id, (target, label, _)) in saved.iter().enumerate() {
        text.push_str(&format!(
            "[[touch.landscape]]\nid = {id}\nkind = \"button\"\ntarget = \"{target}\"\n\
             behavior = \"momentary\"\nlabel = \"{label}\"\nshape = \"circle\"\n\
             anchor = \"center\"\nnx = 0.0\nny = 0.0\nscale = 1.3\n"
        ));
    }
    let layout = wolf_host::custom_controls::CustomControlsProfile::from_toml(&text)
        .touch
        .expect("a layout");
    assert_eq!(layout.landscape.len(), saved.len());
    for (spec, (target, _, glyph)) in layout.landscape.iter().zip(saved) {
        let item = crate::input::place(spec, (W, H), &crate::input::PadOptions::default());
        // The idle button is the standard one with its glyph, at the custom size.
        let mut standard = canvas_pixels();
        let mut canvas = Canvas::new(&mut standard, W, H).unwrap();
        draw_button(&mut canvas, item.circle, Some(glyph), false);
        assert_eq!(
            differing(&custom_control(&item, false), &standard),
            0,
            "{target}"
        );
    }
}

#[test]
fn a_typed_label_is_drawn_as_typed_and_a_pill_takes_the_glyph_too() {
    use wolf_host::custom_controls::{ButtonShape, ControlTarget};
    for shape in [ButtonShape::Circle, ButtonShape::Pill] {
        for held in [false, true] {
            let default = custom_control(&placed(ControlTarget::Confirm, "OK", shape), held);
            // A glyph, not the two letters, which a button of another target still spells out.
            let spelled = custom_control(&placed(ControlTarget::Cancel, "OK", shape), held);
            assert!(differing(&default, &spelled) > 0, "{shape:?} {held}");
            // The same glyph whatever the word it replaces.
            let other = custom_control(&placed(ControlTarget::Pad(1), "P1", shape), held);
            assert!(differing(&default, &other) > 0, "P1 keeps its text");
            let typed = custom_control(&placed(ControlTarget::Confirm, "Jump", shape), held);
            let typed_elsewhere =
                custom_control(&placed(ControlTarget::Cancel, "Jump", shape), held);
            assert_eq!(differing(&typed, &typed_elsewhere), 0, "{shape:?} {held}");
        }
    }
}
