use std::cell::RefCell;
use std::rc::Rc;

use pretty_assertions::assert_eq;
use wolf_host::DpadStyle;
use wolf_host::custom_controls::{
    AnchorCorner, ButtonBehavior, ButtonShape, ControlTarget, OrientationLayout, TouchControlKind,
    TouchControlSpec,
};
use wolf_host::pack_config::ButtonArrangement;

use super::*;
use crate::input::{PadOptions, TouchTracker};

/// An image in plain memory; dropping it frees it, which `alive` counts.
struct Image {
    rect: PixelRect,
    texels: RefCell<Vec<u8>>,
    /// The screen the image was made to be placed on.
    screen: (u32, u32),
    _alive: Rc<()>,
}

#[derive(Default)]
struct Store {
    created: usize,
    /// Texels written into an image already made.
    written: usize,
    alive: Rc<()>,
    /// The screen of the update under way, as the GPU's store is given it.
    screen: (u32, u32),
}

impl Store {
    fn alive(&self) -> usize {
        Rc::strong_count(&self.alive) - 1
    }
}

impl MaskStore for Store {
    type Image = Image;

    fn create(&mut self, rect: PixelRect, mask: &[u8]) -> Image {
        assert_eq!(mask.len(), rect.area() * 2);
        self.created += 1;
        Image {
            rect,
            texels: RefCell::new(mask.to_vec()),
            screen: self.screen,
            _alive: self.alive.clone(),
        }
    }

    fn write(&mut self, image: &Image, area: PixelRect, mask: &[u8]) {
        assert_eq!(mask.len(), area.area() * 2);
        self.written += area.area();
        let mut texels = image.texels.borrow_mut();
        let row = image.rect.width as usize * 2;
        for (y, line) in mask.chunks_exact(area.width as usize * 2).enumerate() {
            let at = (area.y as usize + y) * row + area.x as usize * 2;
            texels[at..at + line.len()].copy_from_slice(line);
        }
    }
}

type Images = PadImages<Image>;

/// Updates with the same state until nothing is left to prepare; returns the calls it took.
fn warm_up(images: &mut Images, store: &mut Store, state: &HudState, screen: (u32, u32)) -> usize {
    images.update(store, Some(state.clone()), screen);
    let mut calls = 1;
    while images.pending {
        let before = store.created;
        images.update(store, Some(state.clone()), screen);
        assert!(store.created <= before + 1, "one image a frame");
        calls += 1;
        assert!(calls < 200);
    }
    calls
}

/// The images on screen over `region`, as one mask: each texel painted by one image at most, so
/// that blending them one after another is blending the one mask.
fn composed<'a>(images: impl Iterator<Item = &'a Image>, region: PixelRect) -> Vec<u8> {
    let mut all = vec![0_u8; region.area() * 2];
    for image in images {
        let texels = image.texels.borrow();
        let r = image.rect;
        for y in 0..r.height {
            for x in 0..r.width {
                let from = (y * r.width + x) as usize * 2;
                if texels[from..from + 2] == [0, 0] {
                    continue;
                }
                let (sx, sy) = (r.x + x, r.y + y);
                assert!(region.contains(sx, sy), "painted outside the cluster");
                let to = ((sy - region.y) * region.width + sx - region.x) as usize * 2;
                assert_eq!(all[to..to + 2], [0, 0], "two images paint ({sx}, {sy})");
                all[to..to + 2].copy_from_slice(&texels[from..from + 2]);
            }
        }
    }
    all
}

/// Holds what is on screen to the drawing of each cluster, or control, in one piece.
fn assert_same_pixels(images: &Images, state: &HudState, screen: (u32, u32), what: &str) {
    let mut drawn = images.drawn();
    let regions = state.regions(screen);
    if state.custom.is_some() {
        for (at, region) in regions.into_iter().enumerate() {
            let Some(region) = region else { continue };
            let (rect, image) = drawn.next().expect("an image for the control");
            assert_eq!(rect, region, "{what}: control {at}");
            assert!(
                *image.texels.borrow() == state.custom_mask(at, region),
                "{what}: control {at} differs"
            );
        }
        assert!(drawn.next().is_none(), "{what}");
        return;
    }
    if let Some(region) = regions[0] {
        let (rect, image) = drawn.next().expect("the directional control");
        assert_eq!(rect, region, "{what}");
        assert!(
            *image.texels.borrow() == state.mask(region),
            "{what}: the directional control differs"
        );
    }
    if let Some(region) = regions[1] {
        let buttons = composed(drawn.map(|(_, image)| image), region);
        assert!(buttons == state.mask(region), "{what}: the buttons differ");
    }
}

#[test]
fn every_direction_after_every_other_has_the_same_pixels() {
    let screen = (960, 540);
    for style in [DpadStyle::Cross4Way, DpadStyle::Octagon8Way] {
        let (_, idle) = idle_state(screen, options(style, Default::default(), 0));
        let looks = dpad_rest_looks(style);
        let (mut images, mut store) = (Images::default(), Store::default());
        // A first look other than idle is the one the others are kept against.
        for first in [0, looks[1]] {
            images.clear();
            for &from in looks {
                for &to in looks {
                    for bits in [first, from, to] {
                        let mut state = idle.clone();
                        state.dpad = directions(bits);
                        images.update(&mut store, Some(state.clone()), screen);
                        let what = format!("{style:?} {from} to {to}");
                        assert_same_pixels(&images, &state, screen, &what);
                    }
                }
            }
        }
    }
}

#[test]
fn a_very_large_pad_keeps_a_bounded_number_of_bytes() {
    let screen = (2344, 2156);
    let mut largest = options(DpadStyle::Octagon8Way, Default::default(), 0);
    largest.scale = 3.0;
    let (_, idle) = idle_state(screen, largest);
    let (mut images, mut store) = (Images::default(), Store::default());
    warm_up(&mut images, &mut store, &idle, screen);
    for state in states(&idle) {
        images.update(&mut store, Some(state.clone()), screen);
        assert_same_pixels(&images, &state, screen, "scale 3");
    }
    let bases: usize = state_area(&idle, screen) * 2;
    let (_, cpu) = images.bytes();
    assert!(cpu <= bases + 2 * KEPT_BUDGET, "{cpu}");
}

/// The texels of the standard pad's two cluster rectangles.
fn state_area(state: &HudState, screen: (u32, u32)) -> usize {
    state
        .regions(screen)
        .iter()
        .flatten()
        .map(PixelRect::area)
        .sum()
}

/// The knob positions tried, as fractions of the stick's radius: whole and broken pixels, the
/// middle, the rim.
const KNOBS: [(f64, f64); 6] = [
    (0.0, 0.0),
    (0.513, 0.0),
    (0.521, 0.013),
    (-0.7, 0.714),
    (0.0, -1.0),
    (0.9, 0.31),
];

/// Every held state of `idle`, one after another on the same images.
fn states(idle: &HudState) -> Vec<HudState> {
    let style = idle.layout.style;
    let radius = idle.layout.dpad.radius;
    let looks = dpad_rest_looks(style);
    (0..16_usize)
        .map(|k| {
            let mut state = idle.clone();
            state.held = std::array::from_fn(|at| k & (1 << at) != 0);
            state.dpad = directions(looks[k % looks.len()]);
            if is_joystick(style) && k % 4 != 0 {
                let (x, y) = KNOBS[k % KNOBS.len()];
                state.knob = Some((x * radius, y * radius));
            }
            state
        })
        .collect()
}

fn idle_state(screen: (u32, u32), options: PadOptions) -> (TouchTracker, HudState) {
    let mut tracker = TouchTracker::new(screen.0, screen.1);
    tracker.set_options(options);
    let state = HudState::of(&tracker).expect("the gamepad is shown");
    (tracker, state)
}

const STYLES: [DpadStyle; 4] = [
    DpadStyle::Cross4Way,
    DpadStyle::Octagon8Way,
    DpadStyle::Joystick,
    DpadStyle::DynamicJoystick,
];

fn options(style: DpadStyle, arrangement: ButtonArrangement, variant: usize) -> PadOptions {
    let mut options = PadOptions {
        style,
        ..PadOptions::default()
    };
    options.touch_layout.button_arrangement = arrangement;
    match variant {
        1 => options.scale = 0.63,
        2 => {
            options.scale = 1.47;
            options.opacity = 0.9;
            options.left_handed = true;
        }
        _ => {}
    }
    options
}

/// The state with the dynamic joystick under a finger, so it has a patch.
fn touched(screen: (u32, u32), options: PadOptions) -> HudState {
    let (mut tracker, state) = idle_state(screen, options);
    if options.style != DpadStyle::DynamicJoystick {
        return state;
    }
    let left = if options.left_handed { 0.77 } else { 0.23 };
    tracker.press(
        1,
        f64::from(screen.0) * left,
        f64::from(screen.1) * 0.61 + 0.37,
    );
    let state = HudState::of(&tracker).expect("the gamepad is shown");
    assert!(state.layout.dpad_visible, "the stick is under the finger");
    state
}

fn check_every_state(screen: (u32, u32), idle: &HudState, what: &str) {
    let (mut images, mut store) = (Images::default(), Store::default());
    for (k, state) in states(idle).into_iter().enumerate() {
        images.update(&mut store, Some(state.clone()), screen);
        assert_same_pixels(&images, &state, screen, &format!("{what}, state {k}"));
    }
}

#[test]
fn the_prepared_images_are_the_pixels_of_the_whole_drawing() {
    for style in STYLES {
        for arrangement in ButtonArrangement::ALL {
            for (variant, screen) in [(960, 540), (540, 960), (1280, 800)]
                .into_iter()
                .enumerate()
            {
                let idle = touched(screen, options(style, arrangement, variant));
                let what = format!("{style:?} {arrangement:?} {screen:?}");
                check_every_state(screen, &idle, &what);
                // The pad of four buttons has a Y where Dash's arrow is.
                let mut four = idle.clone();
                four.layout.mode = PadMode::Four;
                check_every_state(screen, &four, &format!("{what}, four buttons"));
            }
        }
    }
}

#[test]
fn the_prepared_images_are_the_same_on_the_foldables_screens() {
    for screen in [(2344, 2156), (1060, 2376)] {
        for style in [DpadStyle::Octagon8Way, DpadStyle::Joystick] {
            for arrangement in [ButtonArrangement::Diamond, ButtonArrangement::Row] {
                let idle = touched(screen, options(style, arrangement, 0));
                check_every_state(
                    screen,
                    &idle,
                    &format!("{style:?} {arrangement:?} {screen:?}"),
                );
            }
        }
    }
}

/// A layout of every kind of control: the D-pad, a round button, a pill and a faint large
/// toggling button.
fn custom_layout() -> OrientationLayout {
    let button = |id, nx, ny, shape, behavior| {
        let kind = TouchControlKind::Button {
            target: ControlTarget::Dik(0x10),
            behavior,
            label: "Qk".to_owned(),
            shape,
        };
        TouchControlSpec::new(id, kind, AnchorCorner::TopLeft, nx, ny)
    };
    let mut faint = button(4, 0.62, 0.55, ButtonShape::Circle, ButtonBehavior::Toggle);
    faint.opacity = Some(0.2);
    faint.scale = 1.6;
    let list = vec![
        TouchControlSpec::new(1, TouchControlKind::Dpad, AnchorCorner::TopLeft, 0.2, 0.7),
        button(2, 0.45, 0.2, ButtonShape::Circle, ButtonBehavior::Momentary),
        button(3, 0.75, 0.3, ButtonShape::Pill, ButtonBehavior::Momentary),
        faint,
    ];
    OrientationLayout {
        portrait: list.clone(),
        landscape: list,
    }
}

#[test]
fn the_players_own_layout_has_the_same_pixels_held_or_not() {
    for style in STYLES {
        for screen in [(1200, 540), (540, 1200)] {
            let mut tracker = TouchTracker::new(screen.0, screen.1);
            tracker.set_options(PadOptions {
                style,
                ..PadOptions::default()
            });
            tracker.set_custom_layout(Some(custom_layout()));
            let idle = HudState::of(&tracker).unwrap();
            let (mut images, mut store) = (Images::default(), Store::default());
            let looks = dpad_rest_looks(style);
            for k in 0..16_usize {
                let mut state = idle.clone();
                for (at, view) in state.custom.as_mut().unwrap().iter_mut().enumerate() {
                    if view.item.is_dpad() {
                        view.dpad.directions = directions(looks[k % looks.len()]);
                        if is_joystick(style) && k % 4 != 0 {
                            let (x, y) = KNOBS[k % KNOBS.len()];
                            let radius = view.item.circle.radius;
                            view.dpad.knob = Some((x * radius, y * radius));
                        }
                    } else {
                        view.active = k & (1 << at) != 0;
                    }
                }
                images.update(&mut store, Some(state.clone()), screen);
                assert_same_pixels(
                    &images,
                    &state,
                    screen,
                    &format!("{style:?} {screen:?} {k}"),
                );
            }
        }
    }
}

#[test]
fn a_press_or_a_new_direction_draws_nothing_once_prepared() {
    let screen = (2344, 2156);
    for style in [DpadStyle::Cross4Way, DpadStyle::Octagon8Way] {
        for arrangement in ButtonArrangement::ALL {
            let (_, idle) = idle_state(screen, options(style, arrangement, 0));
            let (mut images, mut store) = (Images::default(), Store::default());
            warm_up(&mut images, &mut store, &idle, screen);
            let made = (store.created, DRAWINGS.get());
            for state in states(&idle) {
                images.update(&mut store, Some(state), screen);
            }
            assert_eq!(
                (store.created, DRAWINGS.get()),
                made,
                "{style:?} {arrangement:?}"
            );
        }
    }
}

#[test]
fn a_new_layout_draws_only_what_shows_then_one_image_a_frame() {
    let screen = (2344, 2156);
    let (_, idle) = idle_state(screen, PadOptions::default());
    let (mut images, mut store) = (Images::default(), Store::default());
    images.update(&mut store, Some(idle.clone()), screen);
    assert_eq!(store.created, 5, "the directional control and four buttons");
    // warm_up holds every later call to one image.
    let calls = warm_up(&mut images, &mut store, &idle, screen);
    // One texture for the cross's five looks, two for each button.
    assert_eq!(store.created, 9);
    assert!(calls >= 8, "{calls}");
    let drawn = DRAWINGS.get();
    images.update(&mut store, Some(idle), screen);
    assert_eq!((store.created, DRAWINGS.get()), (9, drawn), "nothing left");
}

#[test]
fn the_images_of_a_layout_that_goes_are_freed() {
    let screen = (2344, 2156);
    let (_, idle) = idle_state(screen, PadOptions::default());
    let (mut images, mut store) = (Images::default(), Store::default());
    warm_up(&mut images, &mut store, &idle, screen);
    assert_eq!(store.alive(), 9);

    // Opacity is in the masks.
    let (_, faint) = idle_state(
        screen,
        PadOptions {
            opacity: 0.2,
            ..PadOptions::default()
        },
    );
    images.update(&mut store, Some(faint), screen);
    assert_eq!(store.alive(), 5);
    // Folded: another screen.
    let (_, folded) = idle_state((1060, 2376), PadOptions::default());
    images.update(&mut store, Some(folded), (1060, 2376));
    assert_eq!(store.alive(), 5);
    // Hidden, the pad keeps them.
    images.update(&mut store, None, (1060, 2376));
    assert_eq!((store.alive(), images.drawn().count()), (5, 0));
    images.clear();
    assert_eq!(store.alive(), 0);
}

/// An image is placed on the screen it was made for: after a change of the screen's width or
/// height alone, many patches keep their place and size, and none may keep its image.
#[test]
fn every_image_shown_after_a_screen_change_was_made_for_that_screen() {
    let changes = [
        // A navigation bar or a split screen in landscape, and the same upright.
        ((2400, 1080), (2300, 1080)),
        ((1080, 2400), (1080, 2300)),
    ];
    for (before, after) in changes {
        for (left_handed, custom) in [(false, false), (true, false), (false, true)] {
            for hidden_meanwhile in [false, true] {
                let state = |screen: (u32, u32)| {
                    let mut tracker = TouchTracker::new(screen.0, screen.1);
                    tracker.set_options(PadOptions {
                        left_handed,
                        ..PadOptions::default()
                    });
                    tracker.set_custom_layout(custom.then(custom_layout));
                    HudState::of(&tracker).expect("the gamepad is shown")
                };
                let (mut images, mut store) = (Images::default(), Store::default());
                store.screen = before;
                warm_up(&mut images, &mut store, &state(before), before);
                store.screen = after;
                if hidden_meanwhile {
                    images.update(&mut store, None, after);
                }
                let what = format!("{before:?} to {after:?}, {left_handed} {custom}");
                // The frame of the change, then one with another look.
                let idle = state(after);
                let held = states(&idle).pop().expect("a held state");
                for shown in [idle, held] {
                    images.update(&mut store, Some(shown), after);
                    for (rect, image) in images.drawn() {
                        assert_eq!(image.screen, after, "{what}: {rect:?}");
                    }
                    assert!(images.drawn().count() > 0, "{what}");
                }
            }
        }
    }
}

#[test]
fn a_moving_knob_redraws_its_square_alone() {
    let screen = (2344, 2156);
    let (_, idle) = idle_state(screen, options(DpadStyle::Joystick, Default::default(), 0));
    let (mut images, mut store) = (Images::default(), Store::default());
    warm_up(&mut images, &mut store, &idle, screen);
    let made = store.created;
    let made_drawings = DRAWINGS.get();
    let radius = idle.layout.dpad.radius;
    let mut state = idle.clone();
    for step in 0..20 {
        state.knob = Some((radius * 0.04 * f64::from(step), radius * 0.013));
        images.update(&mut store, Some(state.clone()), screen);
        assert_same_pixels(&images, &state, screen, &format!("step {step}"));
    }
    assert_eq!(store.created, made);
    let patch = state.regions(screen)[0].unwrap().area();
    assert_eq!(DRAWINGS.get(), made_drawings, "the base is kept");
    assert!(store.written < 20 * patch / 3, "{}", store.written);
    // Letting go shows the prepared image again, and the next touch starts from the base.
    images.update(&mut store, Some(idle.clone()), screen);
    assert_same_pixels(&images, &idle, screen, "released");
    state.knob = Some((-radius * 0.5, 0.0));
    images.update(&mut store, Some(state.clone()), screen);
    assert_same_pixels(&images, &state, screen, "touched again");
}

#[test]
fn the_dynamic_joystick_coming_and_going_leaves_the_buttons_alone() {
    let screen = (2344, 2156);
    let options = options(DpadStyle::DynamicJoystick, Default::default(), 0);
    let (mut tracker, idle) = idle_state(screen, options);
    let (mut images, mut store) = (Images::default(), Store::default());
    warm_up(&mut images, &mut store, &idle, screen);
    let made = store.created;
    tracker.press(1, 500.0, 1500.0);
    let state = HudState::of(&tracker).unwrap();
    images.update(&mut store, Some(state.clone()), screen);
    assert_eq!(store.created, made + 1, "the stick's own image");
    assert_same_pixels(&images, &state, screen, "under the finger");
    images.update(&mut store, Some(idle), screen);
    assert_eq!(store.created, made + 1);
}

/// How far a ready image of the knob, moved by whole pixels, would be from the knob drawn where
/// the finger is: printed for the joystick's report.
#[test]
#[ignore = "a measurement to run by hand"]
fn measure_a_knob_moved_by_whole_pixels() {
    let screen = (2344, 2156);
    let (_, idle) = idle_state(screen, options(DpadStyle::Joystick, Default::default(), 0));
    let region = idle.regions(screen)[0].unwrap();
    let radius = idle.layout.dpad.radius;
    let (mut most, mut texels, mut worst) = (0, 0, 0);
    for step in 0..50 {
        let angle = f64::from(step) * 0.7;
        let reach = radius * (0.2 + 0.79 * f64::from(step) / 50.0);
        let mut exact = idle.clone();
        exact.knob = Some((angle.cos() * reach, angle.sin() * reach));
        // The nearest image a move by whole pixels could show, its highlight turned right.
        let mut snapped = exact.clone();
        let whole = |v: f64, centre: f64| (centre + v).round() - centre.round();
        let c = idle.layout.dpad;
        snapped.knob = exact.knob.map(|(x, y)| (whole(x, c.x), whole(y, c.y)));
        let (a, b) = (exact.mask(region), snapped.mask(region));
        let differing = a
            .as_chunks::<2>()
            .0
            .iter()
            .zip(b.as_chunks::<2>().0)
            .filter(|(a, b)| a != b)
            .count();
        most = most.max(differing);
        texels += differing;
        worst = a
            .iter()
            .zip(&b)
            .fold(worst, |w, (a, b)| w.max(a.abs_diff(*b)));
    }
    println!(
        "whole-pixel knob: {} texels differ on average, {most} at most, of {}; {worst} levels apart",
        texels / 50,
        region.area()
    );
}

#[test]
#[ignore = "a timing to run by hand, in release"]
fn time_the_pad_images() {
    let screen = (2344, 2156);
    let median = |mut times: Vec<std::time::Duration>| {
        times.sort();
        times[times.len() / 2]
    };
    for style in [
        DpadStyle::Cross4Way,
        DpadStyle::Octagon8Way,
        DpadStyle::Joystick,
    ] {
        let (_, idle) = idle_state(screen, options(style, Default::default(), 0));
        let (mut images, mut store) = (Images::default(), Store::default());
        let mut first = Vec::new();
        let began = std::time::Instant::now();
        images.update(&mut store, Some(idle.clone()), screen);
        let shown = began.elapsed();
        while images.pending {
            let began = std::time::Instant::now();
            images.update(&mut store, Some(idle.clone()), screen);
            first.push(began.elapsed());
        }
        let slowest = first.iter().max().copied().unwrap();
        let radius = idle.layout.dpad.radius;
        let mut presses = Vec::new();
        let mut moves = Vec::new();
        for k in 0..201_usize {
            let mut state = idle.clone();
            state.held[k % 4] = true;
            state.dpad = directions([1, 2, 4, 8][k % 4]);
            if is_joystick(style) {
                state.knob = Some((radius * 0.003 * k as f64, radius * 0.1));
            }
            let began = std::time::Instant::now();
            images.update(&mut store, Some(state), screen);
            if is_joystick(style) {
                moves.push(began.elapsed());
            } else {
                presses.push(began.elapsed());
            }
        }
        let (gpu, cpu) = images.bytes();
        println!(
            "{style:?}: first frame {shown:?}, then {} frames, slowest {slowest:?}; change {:?}; \
             {gpu} texture bytes, {cpu} bytes kept by the CPU",
            first.len(),
            median(if moves.is_empty() { presses } else { moves }),
        );
    }
    for arrangement in [ButtonArrangement::Diamond, ButtonArrangement::Row] {
        for scale in [1.0, 3.0] {
            let mut options = options(DpadStyle::Octagon8Way, arrangement, 0);
            options.scale = scale;
            let (_, idle) = idle_state(screen, options);
            let (mut images, mut store) = (Images::default(), Store::default());
            warm_up(&mut images, &mut store, &idle, screen);
            let (gpu, cpu) = images.bytes();
            println!(
                "{arrangement:?} at scale {scale}: {gpu} texture bytes, {cpu} bytes kept by \
                 the CPU"
            );
        }
    }
}
