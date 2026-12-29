//! The on-screen gamepad drawn over the game, straight into softbuffer's
//! `0x00RRGGBB` pixels: the directional control (a round pad with a thin ring by default, a cross
//! or a joystick by the player's [`DpadStyle`]) and four equal round buttons with vector glyphs.
//! What is held lights in amber. One fill reads as a faint pane on the black beside the game and
//! as dark glass over it.

use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI, TAU};

use wolf_core::Direction;
use wolf_host::DpadStyle;
use wolf_host::custom_controls::ControlTarget;

use crate::input::{Circle, DpadDirections, HudLayout, PadMode, TouchControl, TouchTracker};

pub(crate) mod custom;

/// The round pad and the buttons at rest: black and white mixed, so the disc is a faint light
/// pane on black and see-through dark glass over the game.
const DISC_FILL: [u8; 4] = [32, 32, 32, 102];
/// The thin ring around the round pad and the buttons.
const DISC_RIM: [u8; 4] = [255, 255, 255, 71];
/// The lettering of a button.
const INK: [u8; 4] = [248, 250, 252, 255];
/// A chevron of the round pad beside no held direction, and beside one.
const CHEVRON: [u8; 4] = [248, 250, 252, 140];
const CHEVRON_NEAR: [u8; 4] = [248, 250, 252, 184];
/// A diagonal's dot at rest.
const DOT: [u8; 4] = [248, 250, 252, 89];
/// What is held: the arc and the held dot, the wedge under them, their glow, a held button.
const AMBER: [u8; 4] = [245, 185, 66, 255];
const AMBER_WEDGE: [u8; 4] = [245, 185, 66, 26];
const AMBER_GLOW: [u8; 4] = [245, 185, 66, 60];
const AMBER_FILL: [u8; 4] = [245, 185, 66, 72];
/// The width of a thin line of the round pad and the buttons, as a fraction of its radius: the
/// 1.5 logical pixels of a 70 pixel pad.
const LINE: f64 = 0.0214;

/// Idle control fills of the cross and the joystick: subtle frosted acrylic.
const IDLE_FILL: [u8; 4] = [20, 20, 20, 65];
/// The lighter pane inside an idle control.
const IDLE_INNER_FILL: [u8; 4] = [255, 255, 255, 28];
/// One-pixel rim of an idle control.
const IDLE_RIM: [u8; 4] = [255, 255, 255, 95];
/// The thin specular ring inside an idle control's rim: the glass dome.
const IDLE_SPECULAR: [u8; 4] = [255, 255, 255, 45];
/// Glyphs and chevrons of an idle control.
const IDLE_LABEL: [u8; 4] = [255, 255, 255, 195];

/// Held controls: illuminated glass with a tactile depression.
const HELD_FILL: [u8; 4] = [255, 255, 255, 145];
/// The halo around a held control.
const HELD_GLOW: [u8; 4] = [255, 255, 255, 55];
/// One-pixel rim of a held control.
const HELD_RIM: [u8; 4] = [255, 255, 255, 230];
/// The specular ring of a held control, brighter as the dome catches the light.
const HELD_SPECULAR: [u8; 4] = [255, 255, 255, 110];
/// Glyphs and chevrons of a held control.
const HELD_LABEL: [u8; 4] = [255, 255, 255, 255];

/// How far a held button sinks: its drawn radius against the idle one.
const PRESS_DEPTH: f64 = 0.94;
/// A held button's halo, as a multiple of its radius.
const HALO: f64 = 1.18;
/// The joystick's knob radius, as a fraction of the base's.
const KNOB: f64 = 0.38;
/// The hub in the middle of the cross and the octagon, as a fraction of the pad's radius.
const HUB: f64 = 0.275;

/// A line from one point to another, in screen pixels.
type Segment = ((f64, f64), (f64, f64));

/// A glyph printed on an action button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Glyph {
    Z,
    X,
    C,
    /// An upward arrow: Dash.
    Shift,
    /// A Y: pad button 4.
    Y,
}

/// The glyph printed on an action button of a pad in `mode`.
pub(crate) fn label(mode: PadMode, control: TouchControl) -> Option<Glyph> {
    match control {
        TouchControl::Dash if mode == PadMode::Four => Some(Glyph::Y),
        TouchControl::Confirm => Some(Glyph::Z),
        TouchControl::Cancel => Some(Glyph::X),
        TouchControl::Sub => Some(Glyph::C),
        TouchControl::Dash => Some(Glyph::Shift),
        TouchControl::Dpad | TouchControl::Custom(_) | TouchControl::GameArea => None,
    }
}

/// The glyph a button of the player's own layout prints instead of `text`: the standard pad's,
/// while `text` is the default label of `target`. A label somebody wrote is printed as written.
pub(crate) fn custom_glyph(target: ControlTarget, text: &str) -> Option<Glyph> {
    let glyph = match target {
        ControlTarget::Confirm => Glyph::Z,
        ControlTarget::Cancel => Glyph::X,
        ControlTarget::Sub => Glyph::C,
        ControlTarget::Dash => Glyph::Shift,
        // The standard pad's fourth button.
        ControlTarget::Pad(4) => Glyph::Y,
        _ => return None,
    };
    (text == target.short_label()).then_some(glyph)
}

/// `v` rounded to a whole pixel; screen coordinates fit an `i32` many times over.
#[allow(clippy::cast_possible_truncation)]
fn px(v: f64) -> i32 {
    v.round() as i32
}

/// A pixel buffer `width` x `height`, `0x00RRGGBB`.
pub(crate) struct Canvas<'a> {
    pixels: &'a mut [u32],
    /// A second buffer of the same size that gets every blend too; empty without one. Drawing
    /// over two backdrops at once works each shape out only once.
    twin: &'a mut [u32],
    width: i32,
    height: i32,
    /// The drawing's pixel that is the canvas's first one.
    origin: (i32, i32),
    /// What every color's alpha is multiplied by: the player's opacity setting over the default.
    alpha: f32,
}

impl<'a> Canvas<'a> {
    /// A canvas over the first `width` x `height` pixels of `pixels`; `None`
    /// when they do not fit an `i32` or `pixels` is too short.
    pub(crate) fn new(pixels: &'a mut [u32], width: u32, height: u32) -> Option<Self> {
        let (w, h) = (i32::try_from(width).ok()?, i32::try_from(height).ok()?);
        let pixels = pixels.get_mut(..(width as usize).checked_mul(height as usize)?)?;
        Some(Self {
            pixels,
            twin: &mut [],
            width: w,
            height: h,
            origin: (0, 0),
            alpha: 1.0,
        })
    }

    /// The canvas as a window of a larger drawing, its first pixel the drawing's `(x, y)`: the
    /// shapes keep their coordinates, so their pixels are those of the whole drawing to the byte.
    pub(crate) fn with_origin(mut self, x: i32, y: i32) -> Self {
        self.origin = (x, y);
        self
    }

    /// The canvas also drawing on `twin`, which holds as many pixels.
    pub(crate) fn with_twin(mut self, twin: &'a mut [u32]) -> Self {
        self.twin = twin;
        self
    }

    /// The canvas with every color's alpha multiplied by `factor` (1.0 changes nothing).
    pub(crate) fn with_alpha(mut self, factor: f32) -> Self {
        self.set_alpha(factor);
        self
    }

    /// Multiplies every color's alpha by `factor` from now on (1.0 changes nothing).
    pub(crate) fn set_alpha(&mut self, factor: f32) {
        self.alpha = if factor.is_finite() {
            factor.max(0.0)
        } else {
            1.0
        };
    }
}

impl Canvas<'_> {
    /// Blends `rgba` over the pixel at `(x, y)`; outside the canvas it does nothing.
    pub(crate) fn blend(&mut self, x: i32, y: i32, rgba: [u8; 4]) {
        let (x, y) = (x - self.origin.0, y - self.origin.1);
        if x < 0 || y < 0 || x >= self.width || y >= self.height {
            return;
        }
        #[allow(clippy::cast_sign_loss)]
        let index = y as usize * self.width as usize + x as usize;
        let rgba = if (self.alpha - 1.0).abs() < f32::EPSILON {
            rgba
        } else {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let alpha = (f32::from(rgba[3]) * self.alpha).round().min(255.0) as u8;
            [rgba[0], rgba[1], rgba[2], alpha]
        };
        if let Some(pixel) = self.pixels.get_mut(index) {
            *pixel = blend_pixel(*pixel, rgba);
        }
        if let Some(pixel) = self.twin.get_mut(index) {
            *pixel = blend_pixel(*pixel, rgba);
        }
    }

    /// Blends `rgba` at `(x, y)` with its alpha scaled by `coverage` (0 to 1), the edge pixels of
    /// a smooth shape.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn paint(&mut self, x: i32, y: i32, rgba: [u8; 4], coverage: f64) {
        if coverage <= 0.0 {
            return;
        }
        let alpha = if coverage >= 1.0 {
            rgba[3]
        } else {
            (f64::from(rgba[3]) * coverage).round() as u8
        };
        if alpha > 0 {
            self.blend(x, y, [rgba[0], rgba[1], rgba[2], alpha]);
        }
    }

    /// Fills the disc of `radius` around `(cx, cy)` with a `border` ring one
    /// pixel wide when given (the ring replaces the fill's edge, not blended
    /// over it twice). The rim is anti-aliased.
    fn disc(&mut self, cx: f64, cy: f64, radius: f64, fill: [u8; 4], border: Option<[u8; 4]>) {
        let reach = px(radius.ceil()) + 1;
        let (mid_x, mid_y) = (px(cx), px(cy));
        // Squares of distances that settle a pixel without its square root: beyond the first
        // nothing is painted, inside the second the fill covers it whole. Both keep half a
        // pixel clear of the exact limits, so rounding cannot change which side a pixel is on.
        let outside = (radius + 1.0).max(0.0).powi(2);
        let inside = (radius - 1.5).max(0.0).powi(2);
        for y in mid_y - reach..=mid_y + reach {
            for x in mid_x - reach..=mid_x + reach {
                // Pixel centers.
                let (dx, dy) = (f64::from(x) + 0.5 - cx, f64::from(y) + 0.5 - cy);
                let squared = dx * dx + dy * dy;
                if squared > outside {
                    continue;
                }
                if squared < inside {
                    self.paint(x, y, fill, 1.0);
                    continue;
                }
                let d = dx.hypot(dy);
                let coverage = (radius - d + 0.5).clamp(0.0, 1.0);
                match border {
                    Some(color) if d > radius - 1.0 => self.paint(x, y, color, coverage),
                    _ => self.paint(x, y, fill, coverage),
                }
            }
        }
    }

    /// Strokes the circle of `radius` around `(cx, cy)` with a line `width` pixels wide,
    /// anti-aliased, over whatever is there.
    fn ring(&mut self, cx: f64, cy: f64, radius: f64, width: f64, rgba: [u8; 4]) {
        let reach = px((radius + width).ceil()) + 1;
        let (mid_x, mid_y) = (px(cx), px(cy));
        // The line lies between these squared distances; see [`Self::disc`].
        let outside = (radius + width / 2.0 + 1.0).max(0.0).powi(2);
        let inside = (radius - width / 2.0 - 1.0).max(0.0).powi(2);
        for y in mid_y - reach..=mid_y + reach {
            for x in mid_x - reach..=mid_x + reach {
                let (dx, dy) = (f64::from(x) + 0.5 - cx, f64::from(y) + 0.5 - cy);
                let squared = dx * dx + dy * dy;
                if squared > outside || squared < inside {
                    continue;
                }
                let d = dx.hypot(dy);
                self.paint(x, y, rgba, width / 2.0 + 0.5 - (d - radius).abs());
            }
        }
    }

    /// Fills the part of the disc of `radius` around `centre` within `half` of the angle `toward`.
    fn wedge(&mut self, (cx, cy): (f64, f64), radius: f64, toward: f64, half: f64, rgba: [u8; 4]) {
        let reach = px(radius.ceil()) + 1;
        for y in px(cy) - reach..=px(cy) + reach {
            for x in px(cx) - reach..=px(cx) + reach {
                let (dx, dy) = (f64::from(x) + 0.5 - cx, f64::from(y) + 0.5 - cy);
                let d = dx.hypot(dy);
                let inside = (radius - d + 0.5).clamp(0.0, 1.0);
                let across = (0.5 - (turn(dy.atan2(dx), toward) - half) * d).clamp(0.0, 1.0);
                self.paint(x, y, rgba, inside * across);
            }
        }
    }

    /// Strokes the arc of `radius` around `centre` within `half` of the angle `toward`, `width`
    /// pixels wide with round ends.
    fn arc(
        &mut self,
        (cx, cy): (f64, f64),
        radius: f64,
        toward: f64,
        half: f64,
        width: f64,
        rgba: [u8; 4],
    ) {
        let end = |angle: f64| (cx + angle.cos() * radius, cy + angle.sin() * radius);
        let ends = [end(toward - half), end(toward + half)];
        let reach = px((radius + width).ceil()) + 1;
        for y in px(cy) - reach..=px(cy) + reach {
            for x in px(cx) - reach..=px(cx) + reach {
                let (fx, fy) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
                let (dx, dy) = (fx - cx, fy - cy);
                let d = if turn(dy.atan2(dx), toward) <= half {
                    (dx.hypot(dy) - radius).abs()
                } else {
                    ends.iter()
                        .map(|&(ex, ey)| (fx - ex).hypot(fy - ey))
                        .fold(f64::INFINITY, f64::min)
                };
                self.paint(x, y, rgba, width / 2.0 + 0.5 - d);
            }
        }
    }

    /// Fills the rounded rectangle `[x0, x1) x [y0, y1)` whose ends are half circles (a capsule
    /// when it is longer than wide), with a `border` one pixel wide when given. The edge is
    /// anti-aliased.
    fn capsule(
        &mut self,
        (x0, y0, x1, y1): (i32, i32, i32, i32),
        fill: [u8; 4],
        border: Option<[u8; 4]>,
    ) {
        let (cx, cy) = (f64::from(x0 + x1) / 2.0, f64::from(y0 + y1) / 2.0);
        let (hx, hy) = (f64::from(x1 - x0) / 2.0, f64::from(y1 - y0) / 2.0);
        let radius = hx.min(hy);
        for y in y0 - 1..=y1 {
            for x in x0 - 1..=x1 {
                let qx = (f64::from(x) + 0.5 - cx).abs() - (hx - radius);
                let qy = (f64::from(y) + 0.5 - cy).abs() - (hy - radius);
                let sd = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - radius;
                let coverage = (0.5 - sd).clamp(0.0, 1.0);
                match border {
                    Some(color) if sd > -1.0 => self.paint(x, y, color, coverage),
                    _ => self.paint(x, y, fill, coverage),
                }
            }
        }
    }

    /// Draws the segment `from`-`to` as a line `width` pixels wide, anti-aliased.
    fn line(&mut self, from: (f64, f64), to: (f64, f64), width: f64, rgba: [u8; 4]) {
        let reach = width / 2.0 + 1.0;
        let (x0, x1) = (px(from.0.min(to.0) - reach), px(from.0.max(to.0) + reach));
        let (y0, y1) = (px(from.1.min(to.1) - reach), px(from.1.max(to.1) + reach));
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let length_sq = dx * dx + dy * dy;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let (sx, sy) = (f64::from(x) + 0.5 - from.0, f64::from(y) + 0.5 - from.1);
                let t = if length_sq <= f64::EPSILON {
                    0.0
                } else {
                    ((sx * dx + sy * dy) / length_sq).clamp(0.0, 1.0)
                };
                let d = (sx - t * dx).hypot(sy - t * dy);
                self.paint(x, y, rgba, width / 2.0 + 0.5 - d);
            }
        }
    }

    /// Strokes the segments `from`-`to` as one shape: lines `width` pixels wide, anti-aliased,
    /// each pixel painted once, so strokes that cross or join do not blend twice.
    fn strokes(&mut self, segments: &[Segment], width: f64, rgba: [u8; 4]) {
        let reach = width / 2.0 + 1.0;
        let points = || segments.iter().flat_map(|&(from, to)| [from, to]);
        let low = |pick: fn((f64, f64)) -> f64| points().map(pick).fold(f64::INFINITY, f64::min);
        let high =
            |pick: fn((f64, f64)) -> f64| points().map(pick).fold(f64::NEG_INFINITY, f64::max);
        if segments.is_empty() {
            return;
        }
        let (x0, x1) = (px(low(|p| p.0) - reach), px(high(|p| p.0) + reach));
        let (y0, y1) = (px(low(|p| p.1) - reach), px(high(|p| p.1) + reach));
        for y in y0..=y1 {
            for x in x0..=x1 {
                let (fx, fy) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
                let d = segments
                    .iter()
                    // A segment whose box is `reach` away cannot paint the pixel.
                    .filter(|&&(from, to)| {
                        fx >= from.0.min(to.0) - reach
                            && fx <= from.0.max(to.0) + reach
                            && fy >= from.1.min(to.1) - reach
                            && fy <= from.1.max(to.1) + reach
                    })
                    .map(|&(from, to)| segment_distance((fx, fy), from, to))
                    .fold(f64::INFINITY, f64::min);
                self.paint(x, y, rgba, width / 2.0 + 0.5 - d);
            }
        }
    }

    /// Draws `glyph` centered on `(cx, cy)`, about `size` pixels tall, in strokes `width` wide.
    fn glyph(&mut self, (cx, cy): (f64, f64), glyph: Glyph, size: f64, width: f64, rgba: [u8; 4]) {
        let h = size / 2.0;
        let at = |u: f64, v: f64| (cx + u * h, cy + v * h);
        let chain = |points: &[(f64, f64)]| -> Vec<Segment> {
            points.windows(2).map(|pair| (pair[0], pair[1])).collect()
        };
        let segments = match glyph {
            Glyph::Z => chain(&[at(-0.7, -0.8), at(0.7, -0.8), at(-0.7, 0.8), at(0.7, 0.8)]),
            Glyph::X => vec![
                (at(-0.7, -0.8), at(0.7, 0.8)),
                (at(0.7, -0.8), at(-0.7, 0.8)),
            ],
            Glyph::C => {
                // An open ring, its gap to the right.
                let steps = 16;
                let points: Vec<(f64, f64)> = (0..=steps)
                    .map(|i| {
                        let angle = PI / 4.0 + TAU * 0.75 * f64::from(i) / f64::from(steps);
                        at(0.85 * angle.cos(), 0.85 * angle.sin())
                    })
                    .collect();
                chain(&points)
            }
            Glyph::Y => vec![
                (at(-0.75, -0.9), at(0.0, 0.0)),
                (at(0.75, -0.9), at(0.0, 0.0)),
                (at(0.0, 0.0), at(0.0, 0.95)),
            ],
            // A hollow upward arrow: a head over a shaft.
            Glyph::Shift => chain(&[
                at(0.0, -0.95),
                at(0.85, -0.05),
                at(0.42, -0.05),
                at(0.42, 0.9),
                at(-0.42, 0.9),
                at(-0.42, -0.05),
                at(-0.85, -0.05),
                at(0.0, -0.95),
            ]),
        };
        self.strokes(&segments, width, rgba);
    }
}

/// `rgba` composited over the opaque `0x00RRGGBB` pixel `dst`.
pub fn blend_pixel(dst: u32, rgba: [u8; 4]) -> u32 {
    let alpha = u32::from(rgba[3]);
    let mix = |src: u8, shift: u32| {
        let below = (dst >> shift) & 0xFF;
        ((u32::from(src) * alpha + below * (255 - alpha) + 127) / 255) << shift
    };
    mix(rgba[0], 16) | mix(rgba[1], 8) | mix(rgba[2], 0)
}

/// The rectangle of the D-pad's arm toward `direction`, as `(x0, y0, x1, y1)`.
/// The arms leave a square at the middle free for the hub.
fn arm(dpad: &Circle, direction: Direction) -> (i32, i32, i32, i32) {
    let reach = dpad.radius;
    let half = dpad.radius * 0.25;
    let (x, y) = (dpad.x, dpad.y);
    let rect = |x0: f64, y0: f64, x1: f64, y1: f64| (px(x0), px(y0), px(x1), px(y1));
    match direction {
        Direction::Up => rect(x - half, y - reach, x + half, y - half),
        Direction::Down => rect(x - half, y + half, x + half, y + reach),
        Direction::Left => rect(x - reach, y - half, x - half, y + half),
        _ => rect(x + half, y - half, x + reach, y + half),
    }
}

/// Draws the gamepad for `tracker`'s layout and held controls over the
/// `width` x `height` pixels in `pixels`, as opaque as the player set it. Draws nothing while
/// the gamepad is off or hidden, or if `pixels` is too short for the size.
pub fn draw_hud(pixels: &mut [u32], width: u32, height: u32, tracker: &TouchTracker) {
    if !tracker.shows_controls() {
        return;
    }
    let Some(canvas) = Canvas::new(pixels, width, height) else {
        return;
    };
    let mut canvas = canvas.with_alpha(tracker.options().alpha_factor());
    if let Some(items) = tracker.custom_items() {
        custom::draw_items(&mut canvas, &items, tracker.layout().style);
        return;
    }
    draw_controls(
        &mut canvas,
        tracker.layout(),
        &DpadView::of(tracker),
        |control| tracker.is_held(control),
    );
}

/// What the directional control shows: the arrows held and, for the joystick, where the finger
/// pulls the knob.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct DpadView {
    pub directions: DpadDirections,
    /// The knob's offset from the middle, in pixels; `None` while nobody touches the pad, and
    /// for a cross or an octagon, which have no knob to show.
    pub knob: Option<(f64, f64)>,
}

impl DpadView {
    /// The directional control as `tracker`'s fingers hold it.
    pub(crate) fn of(tracker: &TouchTracker) -> Self {
        let joystick = matches!(
            tracker.layout().style,
            DpadStyle::Joystick | DpadStyle::DynamicJoystick
        );
        Self {
            directions: tracker.dpad_directions(),
            // A knob kept for the other styles would count as a change at every move of the
            // finger, and the pad would be drawn again for the same picture.
            knob: tracker.knob_offset().filter(|_| joystick),
        }
    }
}

/// Draws the directional control and the four buttons of `layout` on `canvas`: the control as
/// `dpad` holds it, and the buttons `held` reports lit. The canvas may be a window of the
/// screen, with `layout` moved to match; the GPU presenter draws each cluster on a canvas of
/// its own.
pub(crate) fn draw_controls(
    canvas: &mut Canvas,
    layout: &HudLayout,
    dpad: &DpadView,
    held: impl Fn(TouchControl) -> bool,
) {
    draw_dpad(canvas, layout, dpad);
    for control in TouchControl::BUTTONS {
        if let Some(circle) = layout.button(control) {
            draw_button(canvas, circle, label(layout.mode, control), held(control));
        }
    }
}

/// The unit vector a D-pad arm points along, in screen coordinates.
fn outward(direction: Direction) -> (f64, f64) {
    match direction {
        Direction::Up => (0.0, -1.0),
        Direction::Down => (0.0, 1.0),
        Direction::Left => (-1.0, 0.0),
        _ => (1.0, 0.0),
    }
}

const CARDINALS: [Direction; 4] = [
    Direction::Up,
    Direction::Down,
    Direction::Left,
    Direction::Right,
];

/// Draws the directional control `layout` asks for; nothing for drag to walk.
fn draw_dpad(canvas: &mut Canvas, layout: &HudLayout, view: &DpadView) {
    if layout.dpad_visible {
        draw_dpad_at(canvas, &layout.dpad, layout.style, view);
    }
}

/// Draws the directional control of `style` on the circle `dpad`, as `view` holds it.
pub(crate) fn draw_dpad_at(canvas: &mut Canvas, dpad: &Circle, style: DpadStyle, view: &DpadView) {
    match style {
        DpadStyle::Automatic => draw_dpad_disc(canvas, dpad, view.directions, false),
        DpadStyle::Octagon8Way => draw_dpad_disc(canvas, dpad, view.directions, true),
        DpadStyle::Cross4Way => draw_dpad_cross(canvas, dpad, view.directions),
        DpadStyle::Joystick | DpadStyle::DynamicJoystick => {
            draw_shapes(canvas, &joystick_shapes(dpad, view.knob));
        }
    }
}

/// A chevron etched on a facet of the pad, `reach` from the middle toward `(ox, oy)`.
fn draw_chevron(
    canvas: &mut Canvas,
    dpad: &Circle,
    (ox, oy): (f64, f64),
    reach: f64,
    rgba: [u8; 4],
) {
    let (nx, ny) = (-oy, ox);
    let (mid_x, mid_y) = (
        dpad.x + ox * dpad.radius * reach,
        dpad.y + oy * dpad.radius * reach,
    );
    let k = dpad.radius * 0.085;
    let tip = (mid_x + ox * k, mid_y + oy * k);
    let wing = |side: f64| {
        (
            mid_x - ox * k + nx * k * 1.15 * side,
            mid_y - oy * k + ny * k * 1.15 * side,
        )
    };
    let width = (dpad.radius * 0.04).max(1.5);
    canvas.line(tip, wing(1.0), width, rgba);
    canvas.line(tip, wing(-1.0), width, rgba);
}

/// The hub where the arms meet: a round concavity.
fn draw_hub(canvas: &mut Canvas, dpad: &Circle) {
    canvas.disc(dpad.x, dpad.y, dpad.radius * HUB, IDLE_FILL, Some(IDLE_RIM));
    canvas.ring(dpad.x, dpad.y, dpad.radius * HUB * 0.7, 1.0, IDLE_SPECULAR);
}

/// The classic cross: four rounded capsule arms around a round hub, a chevron near each tip.
/// The arm that is held lights up and glows.
fn draw_dpad_cross(canvas: &mut Canvas, dpad: &Circle, held: DpadDirections) {
    let glow = px(dpad.radius * 0.05);
    for direction in CARDINALS {
        // A rounded capsule per arm.
        let rect = arm(dpad, direction);
        let lit = held.holds(direction);
        let (fill, rim, chevron) = if lit {
            let (x0, y0, x1, y1) = rect;
            canvas.capsule(
                (x0 - glow, y0 - glow, x1 + glow, y1 + glow),
                HELD_GLOW,
                None,
            );
            (HELD_FILL, HELD_RIM, HELD_LABEL)
        } else {
            (IDLE_FILL, IDLE_RIM, IDLE_LABEL)
        };
        canvas.capsule(rect, fill, Some(rim));
        if !lit {
            let (x0, y0, x1, y1) = rect;
            canvas.capsule((x0 + 2, y0 + 2, x1 - 2, y1 - 2), IDLE_INNER_FILL, None);
        }
        draw_chevron(canvas, dpad, outward(direction), 0.78, chevron);
    }
    draw_hub(canvas, dpad);
}

/// The angle of the held directions on the screen, clockwise from the right; `None` for none.
fn held_angle(held: DpadDirections) -> Option<f64> {
    let across = i8::from(held.right) - i8::from(held.left);
    let down = i8::from(held.down) - i8::from(held.up);
    (across != 0 || down != 0).then(|| f64::from(down).atan2(f64::from(across)))
}

/// How far the angle `a` is from `b`, in `0..=PI`.
fn turn(a: f64, b: f64) -> f64 {
    let d = (a - b).rem_euclid(TAU);
    d.min(TAU - d)
}

/// The round pad: one disc with a thin ring, four chevrons and, where the hero may walk
/// diagonally (`diagonals`), four dots between them. The held direction is a quarter of the ring
/// in amber over a soft wedge.
fn draw_dpad_disc(canvas: &mut Canvas, dpad: &Circle, held: DpadDirections, diagonals: bool) {
    let (cx, cy, r) = (dpad.x, dpad.y, dpad.radius);
    let line = (r * LINE).max(1.0);
    canvas.disc(cx, cy, r, DISC_FILL, None);
    canvas.ring(cx, cy, r - line / 2.0, line, DISC_RIM);
    let lit = held_angle(held);
    if let Some(angle) = lit {
        canvas.wedge((cx, cy), r, angle, FRAC_PI_4, AMBER_WEDGE);
        canvas.arc((cx, cy), r - line, angle, FRAC_PI_4, r * 0.1, AMBER_GLOW);
        canvas.arc((cx, cy), r - line, angle, FRAC_PI_4, r * 0.043, AMBER);
    }
    for quarter in 0..4 {
        let angle = f64::from(quarter) * FRAC_PI_2;
        let near = lit.is_some_and(|held| turn(held, angle) <= FRAC_PI_4 + 1e-9);
        let ink = if near { CHEVRON_NEAR } else { CHEVRON };
        let (ox, oy) = (angle.cos(), angle.sin());
        let at = |out: f64, side: f64| {
            (
                cx + (ox * out - oy * side) * r,
                cy + (oy * out + ox * side) * r,
            )
        };
        let tip = at(0.857, 0.0);
        canvas.strokes(
            &[(at(0.771, 0.0857), tip), (tip, at(0.771, -0.0857))],
            line,
            ink,
        );
    }
    if !diagonals {
        return;
    }
    for quarter in 0..4 {
        let angle = (f64::from(quarter) + 0.5) * FRAC_PI_2;
        let on = lit.is_some_and(|held| turn(held, angle) < 1e-9);
        let (size, ink) = if on { (0.0314, AMBER) } else { (0.0286, DOT) };
        canvas.disc(
            cx + angle.cos() * r * 0.771,
            cy + angle.sin() * r * 0.771,
            r * size,
            ink,
            None,
        );
    }
}

/// One disc or circle of the virtual joystick.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct StickShape {
    pub centre: (f64, f64),
    pub radius: f64,
    /// The width of the circle's line; `None` for a filled disc.
    pub line: Option<f64>,
    pub fill: [u8; 4],
    /// A disc's one-pixel rim.
    pub border: Option<[u8; 4]>,
}

/// How many shapes make the stick.
pub(crate) const STICK_SHAPES: usize = 8;

/// The virtual analog stick, back to front: a dark glass base with a ring at the dead zone, and a
/// thumb knob that follows the finger (`knob` pixels from the middle, at most the base's radius)
/// and lights up while touched, its highlight turned toward the pull. The CPU draws these shapes
/// on its canvas and the GPU in its shader (`stick.wgsl`).
pub(crate) fn joystick_shapes(
    dpad: &Circle,
    knob: Option<(f64, f64)>,
) -> [StickShape; STICK_SHAPES] {
    let disc = |centre, radius, fill, border| StickShape {
        centre,
        radius,
        line: None,
        fill,
        border,
    };
    let ring = |centre, radius, width, fill| StickShape {
        centre,
        radius,
        line: Some(width),
        fill,
        border: None,
    };
    let middle = (dpad.x, dpad.y);
    let size = dpad.radius * KNOB;
    let (dx, dy) = knob.unwrap_or((0.0, 0.0));
    let (kx, ky) = (dpad.x + dx, dpad.y + dy);
    let pull = dx.hypot(dy);
    let (glow, fill, rim, specular) = if knob.is_some() {
        (HELD_GLOW, HELD_FILL, HELD_RIM, HELD_SPECULAR)
    } else {
        // No halo at rest.
        ([0; 4], IDLE_INNER_FILL, IDLE_RIM, IDLE_SPECULAR)
    };
    // The highlight sits where the knob is pulled, or high on the left at rest.
    let (hx, hy) = if pull > 1.0 {
        (dx / pull, dy / pull)
    } else {
        (-0.5, -0.6)
    };
    [
        disc(middle, dpad.radius, IDLE_FILL, Some(IDLE_RIM)),
        disc(middle, dpad.radius * 0.92, IDLE_INNER_FILL, None),
        ring(
            middle,
            dpad.radius * crate::input::DEAD_ZONE,
            1.0,
            IDLE_SPECULAR,
        ),
        disc((kx, ky), size * HALO, glow, None),
        disc((kx, ky), size, IDLE_FILL, None),
        disc((kx, ky), size, fill, Some(rim)),
        ring((kx, ky), size * 0.8, 1.2, specular),
        disc(
            (kx + hx * size * 0.42, ky + hy * size * 0.42),
            size * 0.22,
            specular,
            None,
        ),
    ]
}

/// Draws [`joystick_shapes`] on `canvas`.
pub(crate) fn draw_shapes(canvas: &mut Canvas, shapes: &[StickShape]) {
    for shape in shapes {
        let (x, y) = shape.centre;
        match shape.line {
            Some(width) => canvas.ring(x, y, shape.radius, width, shape.fill),
            None => canvas.disc(x, y, shape.radius, shape.fill, shape.border),
        }
    }
}

pub(crate) fn draw_button(canvas: &mut Canvas, circle: Circle, glyph: Option<Glyph>, held: bool) {
    let line = (circle.radius * 0.058).max(1.0);
    // A held button sinks a little and lights in amber.
    let radius = if held {
        canvas.disc(circle.x, circle.y, circle.radius * HALO, AMBER_GLOW, None);
        circle.radius * PRESS_DEPTH
    } else {
        circle.radius
    };
    let (fill, rim) = if held {
        (AMBER_FILL, AMBER)
    } else {
        (DISC_FILL, DISC_RIM)
    };
    canvas.disc(circle.x, circle.y, radius, fill, None);
    canvas.ring(circle.x, circle.y, radius - line / 2.0, line, rim);
    if let Some(glyph) = glyph {
        draw_glyph(canvas, (circle.x, circle.y), radius, glyph);
    }
}

/// Prints `glyph` on a button of `radius` around `middle`.
fn draw_glyph(canvas: &mut Canvas, middle: (f64, f64), radius: f64, glyph: Glyph) {
    // The arrow is taller and drawn finer than the letters.
    let (size, width) = if glyph == Glyph::Shift {
        (0.71, 0.06)
    } else {
        (0.58, 0.08)
    };
    canvas.glyph(middle, glyph, radius * size, (radius * width).max(1.5), INK);
}

/// The distance from `point` to the segment from `from` to `to`.
fn segment_distance(point: (f64, f64), from: (f64, f64), to: (f64, f64)) -> f64 {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let length_sq = dx * dx + dy * dy;
    let (sx, sy) = (point.0 - from.0, point.1 - from.1);
    let t = if length_sq <= f64::EPSILON {
        0.0
    } else {
        ((sx * dx + sy * dy) / length_sq).clamp(0.0, 1.0)
    };
    (sx - t * dx).hypot(sy - t * dy)
}

#[cfg(test)]
mod tests;
