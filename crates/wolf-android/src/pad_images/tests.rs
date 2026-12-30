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
use crate::hud::draw_shapes;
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
    /// Joysticks given new shapes.
    moved: usize,
    /// Leaves joysticks unrasterized, to time the pad's own work alone.
    blank_sticks: bool,
    alive: Rc<()>,
    /// The screen of the update under way, as the GPU's store is given it.
    screen: (u32, u32),
}

impl Store {
    fn alive(&self) -> usize {
        Rc::strong_count(&self.alive) - 1
    }

    fn rasterized(&self, stick: &Stick) -> Vec<u8> {
        if self.blank_sticks {
            Vec::new()
        } else {
            rasterized(stick)
        }
    }
}

impl MaskStore for Store {
    type Image = Image;

    fn create(&mut self, rect: PixelRect, mask: &[u8]) -> Image {
        assert_eq!(mask.len(), rect.area() * 4);
        self.created += 1;
        Image {
            rect,
            texels: RefCell::new(mask.to_vec()),
            screen: self.screen,
            _alive: self.alive.clone(),
        }
    }

    fn write(&mut self, image: &Image, area: PixelRect, mask: &[u8]) {
        assert_eq!(mask.len(), area.area() * 4);
        self.written += area.area();
        let mut texels = image.texels.borrow_mut();
        let row = image.rect.width as usize * 4;
        for (y, line) in mask.chunks_exact(area.width as usize * 4).enumerate() {
            let at = (area.y as usize + y) * row + area.x as usize * 4;
            texels[at..at + line.len()].copy_from_slice(line);
        }
    }

    fn stick(&mut self, stick: &Stick) -> Image {
        Image {
            rect: stick.rect,
            texels: RefCell::new(self.rasterized(stick)),
            screen: self.screen,
            _alive: self.alive.clone(),
        }
    }

    fn set_stick(&mut self, image: &Image, stick: &Stick) {
        assert_eq!(image.rect, stick.rect, "a stick that moves is a new one");
        self.moved += 1;
        *image.texels.borrow_mut() = self.rasterized(stick);
    }
}

/// The stick's mask as the CPU draws its shapes; the adapter's drawing of them is held to the
/// same in `gpu`'s tests.
fn rasterized(stick: &Stick) -> Vec<u8> {
    mask_of(stick.rect, (0, 0), |canvas| {
        canvas.set_alpha(stick.opacity);
        draw_shapes(canvas, &stick.shapes);
    })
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

/// The quads over `region` blended one after another, as one mask; and the texels that more than
/// one of them paints.
fn composed<'a>(
    quads: impl Iterator<Item = Drawn<'a, Image>>,
    region: PixelRect,
) -> (Vec<u8>, Vec<bool>) {
    let mut all = vec![0_u8; region.area() * 4];
    let mut painted = vec![0_u8; region.area()];
    for quad in quads {
        let texels = quad.image.texels.borrow();
        let r = quad.rect;
        for y in 0..r.height {
            for x in 0..r.width {
                let from = (y * r.width + x) as usize * 4;
                let texel = &texels[from..from + 4];
                let (sx, sy) = (r.x + x, r.y + y);
                if texel == [0; 4] || quad.cut.is_some_and(|c| !c.contains(sx, sy)) {
                    continue;
                }
                assert!(region.contains(sx, sy), "painted outside the cluster");
                let to = ((sy - region.y) * region.width + sx - region.x) as usize;
                let coverage = texel[3];
                let under = |below: u8| {
                    let value = (u32::from(below) * u32::from(255 - coverage) + 127) / 255;
                    u8::try_from(value).unwrap_or(u8::MAX)
                };
                for (below, &above) in all[to * 4..to * 4 + 4].iter_mut().zip(texel) {
                    *below = above.saturating_add(under(*below));
                }
                painted[to] = painted[to].saturating_add(1);
            }
        }
    }
    (all, painted.into_iter().map(|n| n > 1).collect())
}

/// Holds `quads` to `mask`, the drawing of all they show over `region` in one piece: to the byte
/// where one quad paints, and within two levels where `layered` allows several.
fn assert_composes<'a>(
    quads: impl Iterator<Item = Drawn<'a, Image>>,
    region: PixelRect,
    mask: &[u8],
    layered: bool,
    what: &str,
) {
    let (all, several) = composed(quads, region);
    for (at, several) in several.into_iter().enumerate() {
        assert!(layered || !several, "{what}: two images paint texel {at}");
        let (got, want) = (&all[at * 4..at * 4 + 4], &mask[at * 4..at * 4 + 4]);
        let slack = if several { 2 } else { 0 };
        assert!(
            got.iter().zip(want).all(|(g, w)| g.abs_diff(*w) <= slack),
            "{what}: texel {at} is {got:?}, not {want:?}"
        );
    }
}

/// Holds what is on screen to the drawing of each cluster, or control, in one piece.
fn assert_same_pixels(images: &Images, state: &HudState, screen: (u32, u32), what: &str) {
    let mut drawn = images.drawn().peekable();
    let regions = state.regions(screen);
    if state.custom.is_some() {
        for (at, region) in regions.into_iter().enumerate() {
            let Some(region) = region else { continue };
            let quad = drawn.next().expect("an image for the control");
            assert_eq!(quad.rect, region, "{what}: control {at}");
            assert!(
                *quad.image.texels.borrow() == state.custom_mask(at, region),
                "{what}: control {at} differs"
            );
        }
        assert!(drawn.next().is_none(), "{what}");
        return;
    }
    // A joystick has the buttons as quads of their own over it.
    let layered = is_joystick(state.layout.style);
    if let Some(region) = regions[0] {
        let mut control = vec![drawn.next().expect("the directional control")];
        while let Some(quad) = drawn.next_if(|quad| quad.cut.is_some()) {
            control.push(quad);
        }
        let what = format!("{what}: the directional control");
        assert_composes(
            control.into_iter(),
            region,
            &state.mask(region),
            layered,
            &what,
        );
    }
    if let Some(region) = regions[1] {
        let what = format!("{what}: the buttons");
        assert_composes(drawn, region, &state.mask(region), layered, &what);
    }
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

/// A layout of every kind of control: the D-pad, a round button, an island and a faint large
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
    for style in STYLES {
        for arrangement in ButtonArrangement::ALL {
            let idle = touched(screen, options(style, arrangement, 0));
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
        for (style, left_handed, custom) in [
            (DpadStyle::Cross4Way, false, false),
            (DpadStyle::Cross4Way, true, false),
            (DpadStyle::Cross4Way, false, true),
            (DpadStyle::Joystick, false, false),
            (DpadStyle::Joystick, true, true),
        ] {
            for hidden_meanwhile in [false, true] {
                let state = |screen: (u32, u32)| {
                    let mut tracker = TouchTracker::new(screen.0, screen.1);
                    tracker.set_options(PadOptions {
                        style,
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
                    for quad in images.drawn() {
                        assert_eq!(quad.image.screen, after, "{what}: {:?}", quad.rect);
                    }
                    assert!(images.drawn().count() > 0, "{what}");
                }
            }
        }
    }
}

#[test]
fn a_moving_knob_draws_and_uploads_nothing() {
    let screen = (2344, 2156);
    for arrangement in ButtonArrangement::ALL {
        let (_, idle) = idle_state(screen, options(DpadStyle::Joystick, arrangement, 0));
        let (mut images, mut store) = (Images::default(), Store::default());
        warm_up(&mut images, &mut store, &idle, screen);
        let made = (store.created, store.written, DRAWINGS.get());
        let radius = idle.layout.dpad.radius;
        let mut state = idle.clone();
        for step in 1..20 {
            state.knob = Some((radius * 0.04 * f64::from(step), radius * 0.013));
            images.update(&mut store, Some(state.clone()), screen);
            assert_same_pixels(&images, &state, screen, &format!("step {step}"));
        }
        images.update(&mut store, Some(idle.clone()), screen);
        assert_same_pixels(&images, &idle, screen, "released");
        assert_eq!(
            (store.created, store.written, DRAWINGS.get()),
            made,
            "{arrangement:?}"
        );
        assert_eq!(
            store.moved, 20,
            "{arrangement:?}: one write of shapes a move"
        );
    }
}

#[test]
fn the_dynamic_joystick_comes_and_goes_without_a_drawing() {
    let screen = (2344, 2156);
    let options = options(DpadStyle::DynamicJoystick, Default::default(), 0);
    let (mut tracker, idle) = idle_state(screen, options);
    let (mut images, mut store) = (Images::default(), Store::default());
    warm_up(&mut images, &mut store, &idle, screen);
    let made = (store.created, DRAWINGS.get());
    for (finger, x) in [(1, 500.25), (2, 731.5)] {
        tracker.press(finger, x, 1500.0);
        let state = HudState::of(&tracker).unwrap();
        images.update(&mut store, Some(state.clone()), screen);
        assert_same_pixels(&images, &state, screen, "under the finger");
        tracker.release(finger);
        images.update(&mut store, Some(idle.clone()), screen);
    }
    assert_eq!((store.created, DRAWINGS.get()), made);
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
        store.blank_sticks = true;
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

#[test]
fn a_new_label_or_target_redraws_the_button() {
    let screen = (1200, 540);
    let mut tracker = TouchTracker::new(screen.0, screen.1);
    tracker.set_custom_layout(Some(custom_layout()));
    let idle = HudState::of(&tracker).unwrap();
    let (mut images, mut store) = (Images::default(), Store::default());
    warm_up(&mut images, &mut store, &idle, screen);
    let changes: [(ControlTarget, &str); 4] = [
        (ControlTarget::Confirm, "Qk"),
        (ControlTarget::Confirm, "OK"),
        (ControlTarget::Cancel, "OK"),
        (ControlTarget::Cancel, "Back"),
    ];
    for (target, label) in changes {
        let mut state = idle.clone();
        for view in state.custom.as_mut().unwrap() {
            if let crate::input::PadItemKind::Button {
                target: bound,
                label: text,
                ..
            } = &mut view.item.kind
            {
                *bound = target;
                label.clone_into(text);
            }
        }
        warm_up(&mut images, &mut store, &state, screen);
        assert_same_pixels(&images, &state, screen, &format!("{target:?} {label}"));
    }
}
