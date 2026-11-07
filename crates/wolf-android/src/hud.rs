// crates/wolf-android/src/hud.rs
//! The on-screen gamepad drawn over the game, straight into softbuffer's
//! `0x00RRGGBB` pixels: a glassmorphic directional control (a cross, an octagon or a joystick,
//! by the player's [`DpadStyle`]) and four round buttons with vector glyphs. Controls are frosted
//! acrylic when idle and illuminated glass, pressed in a little, when held.

use std::f64::consts::{FRAC_PI_4, PI, TAU};

use wolf_core::Direction;
use wolf_host::DpadStyle;

use crate::input::{Circle, DpadDirections, HudLayout, PadMode, TouchControl, TouchTracker};

/// Idle control fills: subtle frosted acrylic.
const IDLE_FILL: [u8; 4] = [20, 20, 26, 65];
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
enum Glyph {
    Z,
    X,
    C,
    /// An upward arrow: Dash.
    Shift,
    /// A Y: pad button 4.
    Y,
}

/// The glyph printed on an action button of a pad in `mode`.
fn label(mode: PadMode, control: TouchControl) -> Option<Glyph> {
    match control {
        TouchControl::Dash if mode == PadMode::Four => Some(Glyph::Y),
        TouchControl::Confirm => Some(Glyph::Z),
        TouchControl::Cancel => Some(Glyph::X),
        TouchControl::Sub => Some(Glyph::C),
        TouchControl::Dash => Some(Glyph::Shift),
        TouchControl::Dpad | TouchControl::GameArea => None,
    }
}

/// `v` rounded to a whole pixel; screen coordinates fit an `i32` many times over.
#[allow(clippy::cast_possible_truncation)]
fn px(v: f64) -> i32 {
    v.round() as i32
}

/// A pixel buffer `width` x `height`, `0x00RRGGBB`.
pub(crate) struct Canvas<'a> {
    pixels: &'a mut [u32],
    width: i32,
    height: i32,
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
            width: w,
            height: h,
            alpha: 1.0,
        })
    }

    /// The canvas with every color's alpha multiplied by `factor` (1.0 changes nothing).
    pub(crate) fn with_alpha(mut self, factor: f32) -> Self {
        self.alpha = if factor.is_finite() {
            factor.max(0.0)
        } else {
            1.0
        };
        self
    }
}

impl Canvas<'_> {
    /// Blends `rgba` over the pixel at `(x, y)`; outside the canvas it does nothing.
    pub(crate) fn blend(&mut self, x: i32, y: i32, rgba: [u8; 4]) {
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
        for y in mid_y - reach..=mid_y + reach {
            for x in mid_x - reach..=mid_x + reach {
                // Pixel centers.
                let d = (f64::from(x) + 0.5 - cx).hypot(f64::from(y) + 0.5 - cy);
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
        for y in mid_y - reach..=mid_y + reach {
            for x in mid_x - reach..=mid_x + reach {
                let d = (f64::from(x) + 0.5 - cx).hypot(f64::from(y) + 0.5 - cy);
                self.paint(x, y, rgba, width / 2.0 + 0.5 - (d - radius).abs());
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

    /// Fills the convex polygon `points` (in either winding), with a `border` one pixel wide when
    /// given. The edge is anti-aliased.
    fn polygon(&mut self, points: &[(f64, f64)], fill: [u8; 4], border: Option<[u8; 4]>) {
        if points.len() < 3 {
            return;
        }
        #[allow(clippy::cast_precision_loss)]
        let count = points.len() as f64;
        let middle = (
            points.iter().map(|p| p.0).sum::<f64>() / count,
            points.iter().map(|p| p.1).sum::<f64>() / count,
        );
        // Each edge as an outward unit normal and the offset of the line along it.
        let edges: Vec<(f64, f64, f64)> = points
            .iter()
            .zip(points.iter().cycle().skip(1))
            .filter_map(|(a, b)| {
                let (ex, ey) = (b.0 - a.0, b.1 - a.1);
                let length = ex.hypot(ey);
                if length <= f64::EPSILON {
                    return None;
                }
                let (mut nx, mut ny) = (ey / length, -ex / length);
                if nx * (a.0 - middle.0) + ny * (a.1 - middle.1) < 0.0 {
                    (nx, ny) = (-nx, -ny);
                }
                Some((nx, ny, nx * a.0 + ny * a.1))
            })
            .collect();
        let reach = 1.0;
        let x0 = px(points.iter().map(|p| p.0).fold(f64::INFINITY, f64::min) - reach);
        let x1 = px(points.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max) + reach);
        let y0 = px(points.iter().map(|p| p.1).fold(f64::INFINITY, f64::min) - reach);
        let y1 = px(points.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max) + reach);
        for y in y0..=y1 {
            for x in x0..=x1 {
                let (fx, fy) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
                let sd = edges
                    .iter()
                    .map(|&(nx, ny, c)| nx * fx + ny * fy - c)
                    .fold(f64::NEG_INFINITY, f64::max);
                let coverage = (0.5 - sd).clamp(0.0, 1.0);
                match border {
                    Some(color) if sd > -1.0 => self.paint(x, y, color, coverage),
                    _ => self.paint(x, y, fill, coverage),
                }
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
                    .map(|&(from, to)| {
                        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
                        let length_sq = dx * dx + dy * dy;
                        let (sx, sy) = (fx - from.0, fy - from.1);
                        let t = if length_sq <= f64::EPSILON {
                            0.0
                        } else {
                            ((sx * dx + sy * dy) / length_sq).clamp(0.0, 1.0)
                        };
                        (sx - t * dx).hypot(sy - t * dy)
                    })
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
    /// The knob's offset from the middle, in pixels; `None` while nobody touches the pad.
    pub knob: Option<(f64, f64)>,
}

impl DpadView {
    /// The directional control as `tracker`'s fingers hold it.
    pub(crate) fn of(tracker: &TouchTracker) -> Self {
        Self {
            directions: tracker.dpad_directions(),
            knob: tracker.knob_offset(),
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
    if !layout.dpad_visible {
        return;
    }
    match layout.style {
        DpadStyle::Cross4Way => draw_dpad_cross(canvas, &layout.dpad, view.directions),
        DpadStyle::Octagon8Way => draw_dpad_octagon(canvas, &layout.dpad, view.directions),
        DpadStyle::Joystick | DpadStyle::DynamicJoystick => {
            draw_virtual_joystick(canvas, &layout.dpad, view.knob);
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

/// The corner of the octagon between sector `k` and sector `k + 1`, `fraction` of the pad's
/// radius from the middle. Sector 0 is centered on the right, and they run clockwise on the
/// screen, 45 degrees each.
fn octagon_corner(dpad: &Circle, k: i32, fraction: f64) -> (f64, f64) {
    let angle = (f64::from(k) + 0.5) * FRAC_PI_4;
    (
        dpad.x + angle.cos() * dpad.radius * fraction,
        dpad.y + angle.sin() * dpad.radius * fraction,
    )
}

/// The sector a set of arrows lights: the cardinal or the diagonal; `None` for nothing.
fn lit_sector(held: DpadDirections) -> Option<i32> {
    match (held.up, held.down, held.left, held.right) {
        (false, false, false, true) => Some(0),
        (false, true, false, true) => Some(1),
        (false, true, false, false) => Some(2),
        (false, true, true, false) => Some(3),
        (false, false, true, false) => Some(4),
        (true, false, true, false) => Some(5),
        (true, false, false, false) => Some(6),
        (true, false, false, true) => Some(7),
        _ => None,
    }
}

/// The faceted octagon: eight sectors of 45 degrees between etched dividers, a chevron on each
/// cardinal facet and a diamond pip on each diagonal one. The sector that is held lights up, a
/// whole wedge for a diagonal.
fn draw_dpad_octagon(canvas: &mut Canvas, dpad: &Circle, held: DpadDirections) {
    let outline: Vec<(f64, f64)> = (0..8).map(|k| octagon_corner(dpad, k, 1.0)).collect();
    canvas.polygon(&outline, IDLE_FILL, Some(IDLE_RIM));
    let inner: Vec<(f64, f64)> = (0..8).map(|k| octagon_corner(dpad, k, 0.9)).collect();
    canvas.polygon(&inner, IDLE_INNER_FILL, None);

    let lit = lit_sector(held);
    if let Some(sector) = lit {
        // The wedge between two dividers, from the hub to the rim.
        let wedge = [
            octagon_corner(dpad, sector - 1, HUB),
            octagon_corner(dpad, sector - 1, 1.0),
            octagon_corner(dpad, sector, 1.0),
            octagon_corner(dpad, sector, HUB),
        ];
        canvas.polygon(&wedge, HELD_FILL, Some(HELD_RIM));
    }
    // Etched dividers between the sectors.
    for k in 0..8 {
        canvas.line(
            octagon_corner(dpad, k, HUB),
            octagon_corner(dpad, k, 0.97),
            1.0,
            IDLE_SPECULAR,
        );
    }
    for sector in 0..8 {
        let angle = f64::from(sector) * FRAC_PI_4;
        let toward = (angle.cos(), angle.sin());
        let ink = if lit == Some(sector) {
            HELD_LABEL
        } else {
            IDLE_LABEL
        };
        if sector % 2 == 0 {
            draw_chevron(canvas, dpad, toward, 0.78, ink);
        } else {
            // A diamond pip.
            let r = dpad.radius * 0.72;
            let (px_, py_) = (dpad.x + toward.0 * r, dpad.y + toward.1 * r);
            let k = dpad.radius * 0.045;
            let diamond = [
                (px_, py_ - k),
                (px_ + k, py_),
                (px_, py_ + k),
                (px_ - k, py_),
            ];
            canvas.polygon(&diamond, ink, None);
        }
    }
    draw_hub(canvas, dpad);
}

/// The virtual analog stick: a dark glass base with a ring at the dead zone, and a thumb knob
/// that follows the finger (`knob` pixels from the middle, at most the base's radius) and lights
/// up while touched, its highlight turned toward the pull.
fn draw_virtual_joystick(canvas: &mut Canvas, dpad: &Circle, knob: Option<(f64, f64)>) {
    canvas.disc(dpad.x, dpad.y, dpad.radius, IDLE_FILL, Some(IDLE_RIM));
    canvas.disc(dpad.x, dpad.y, dpad.radius * 0.92, IDLE_INNER_FILL, None);
    canvas.ring(
        dpad.x,
        dpad.y,
        dpad.radius * crate::input::DEAD_ZONE,
        1.0,
        IDLE_SPECULAR,
    );
    let size = dpad.radius * KNOB;
    let (dx, dy) = knob.unwrap_or((0.0, 0.0));
    let (kx, ky) = (dpad.x + dx, dpad.y + dy);
    let pull = dx.hypot(dy);
    let (fill, rim, specular) = if knob.is_some() {
        canvas.disc(kx, ky, size * HALO, HELD_GLOW, None);
        (HELD_FILL, HELD_RIM, HELD_SPECULAR)
    } else {
        (IDLE_INNER_FILL, IDLE_RIM, IDLE_SPECULAR)
    };
    canvas.disc(kx, ky, size, IDLE_FILL, None);
    canvas.disc(kx, ky, size, fill, Some(rim));
    canvas.ring(kx, ky, size * 0.8, 1.2, specular);
    // The highlight sits where the knob is pulled, or high on the left at rest.
    let (hx, hy) = if pull > 1.0 {
        (dx / pull, dy / pull)
    } else {
        (-0.5, -0.6)
    };
    canvas.disc(
        kx + hx * size * 0.42,
        ky + hy * size * 0.42,
        size * 0.22,
        specular,
        None,
    );
}

fn draw_button(canvas: &mut Canvas, circle: Circle, glyph: Option<Glyph>, held: bool) {
    let (radius, ink) = if held {
        // The button sinks a little and its glass lights up.
        canvas.disc(circle.x, circle.y, circle.radius * HALO, HELD_GLOW, None);
        let radius = circle.radius * PRESS_DEPTH;
        canvas.disc(circle.x, circle.y, radius, HELD_FILL, Some(HELD_RIM));
        canvas.ring(circle.x, circle.y, radius * 0.82, 1.2, HELD_SPECULAR);
        (radius, HELD_LABEL)
    } else {
        canvas.disc(circle.x, circle.y, circle.radius, IDLE_FILL, Some(IDLE_RIM));
        canvas.disc(
            circle.x,
            circle.y,
            circle.radius * 0.9,
            IDLE_INNER_FILL,
            None,
        );
        canvas.ring(circle.x, circle.y, circle.radius * 0.85, 1.0, IDLE_SPECULAR);
        (circle.radius, IDLE_LABEL)
    };
    if let Some(glyph) = glyph {
        let width = (radius * 0.12).max(1.5);
        canvas.glyph((circle.x, circle.y), glyph, radius * 0.9, width, ink);
    }
}

#[cfg(test)]
mod tests {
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
    fn idle_controls_are_frosted_glass() {
        let t = TouchTracker::new(W, H);
        let pixels = drawn(&t);
        let c = t.layout().confirm;
        // The disc beside its glyph is the dark glass with the light pane over it.
        let sample = at(&pixels, c.x + c.radius * 0.6, c.y);
        assert_eq!(sample, idle_pane());
        // Far from every control the backdrop is untouched.
        assert_eq!(at(&pixels, f64::from(W) / 2.0, 10.0), BACKDROP);
        assert_eq!(at(&pixels, 0.0, 0.0), BACKDROP);
    }

    #[test]
    fn a_held_button_is_brighter_and_glows() {
        let mut t = TouchTracker::new(W, H);
        let c = t.layout().cancel;
        let idle = drawn(&t);
        t.press(1, c.x, c.y);
        let held = drawn(&t);
        let beside = (c.x + c.radius * 0.6, c.y);
        assert_eq!(at(&held, beside.0, beside.1), held_pane());
        assert!(at(&held, beside.0, beside.1) > at(&idle, beside.0, beside.1));
        // The halo reaches past the idle button's edge.
        let halo = (c.x + c.radius * 1.06, c.y);
        assert_eq!(at(&idle, halo.0, halo.1), BACKDROP);
        assert_eq!(at(&held, halo.0, halo.1), blend_pixel(BACKDROP, HELD_GLOW));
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
        let ink = blend_pixel(idle_pane(), IDLE_LABEL);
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
        let ink = blend_pixel(idle_pane(), IDLE_LABEL);
        let lit = |control: TouchControl, u: f64, v: f64| {
            let c = t.layout().button(control).unwrap();
            // `u` and `v` in tenths of the radius from the middle.
            let (x, y) = (c.x + u * c.radius / 10.0, c.y + v * c.radius / 10.0);
            let around = [(0.0, 0.0), (1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)];
            around
                .iter()
                .any(|(dx, dy)| at(&pixels, x + dx, y + dy) == ink)
        };
        // Z: top bar, bottom bar and the diagonal between, nothing on the left of the middle.
        assert!(lit(TouchControl::Confirm, 0.0, -3.5));
        assert!(lit(TouchControl::Confirm, 0.0, 3.5));
        assert!(lit(TouchControl::Confirm, 0.0, 0.0));
        assert!(!lit(TouchControl::Confirm, -2.5, 0.0));
        // X: both diagonals cross in the middle, the bars of the Z are not there.
        assert!(lit(TouchControl::Cancel, 0.0, 0.0));
        assert!(lit(TouchControl::Cancel, -2.5, -2.8));
        assert!(!lit(TouchControl::Cancel, 0.0, -3.5));
        // C: open to the right, closed to the left.
        assert!(lit(TouchControl::Sub, -3.6, 0.0));
        assert!(!lit(TouchControl::Sub, 3.6, 0.0));
        // The arrow points up: a head at the top, a shaft below, nothing at its sides.
        assert!(lit(TouchControl::Dash, 0.0, -4.0));
        assert!(lit(TouchControl::Dash, 0.0, 3.8));
        assert!(!lit(TouchControl::Dash, -3.5, 3.0));
    }

    #[test]
    fn the_held_dpad_arm_lights_alone() {
        let mut t = TouchTracker::new(W, H);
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
        let t = TouchTracker::new(W, H);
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
        let t = TouchTracker::new(W, H);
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
        let t = TouchTracker::new(W, H);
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
        let mut t = TouchTracker::new(W, H);
        let d = t.layout().dpad;
        let reach = d.radius * (0.78 + 0.085);
        let idle = at(&drawn(&t), d.x + reach, d.y);
        t.press(1, d.x + d.radius * 0.6, d.y);
        let held = at(&drawn(&t), d.x + reach, d.y);
        assert!(held > idle, "{held:#x} against {idle:#x}");
    }

    #[test]
    fn buttons_have_a_specular_ring_inside_the_rim() {
        let mut t = TouchTracker::new(W, H);
        let c = t.layout().confirm;
        let ring_value = |pixels: &[u32], at_radius: f64| {
            (-1..=1)
                .map(|dx| at(pixels, c.x + c.radius * at_radius + f64::from(dx), c.y))
                .max()
                .unwrap()
        };
        let idle = ring_value(&drawn(&t), 0.85);
        assert!(idle > idle_pane(), "the ring is brighter than the dome");
        assert!(
            idle < blend_pixel(idle_pane(), [255, 255, 255, 120]),
            "but still faint"
        );
        t.press(1, c.x, c.y);
        let held_pixels = drawn(&t);
        // A pressed button sinks to 0.94 of its radius, its ring with it.
        let held = ring_value(&held_pixels, 0.94 * 0.82);
        assert!(held > held_pane(), "the held dome keeps its ring");
        // Between the glyph and the ring the dome is the plain lit glass.
        assert_eq!(at(&held_pixels, c.x + c.radius * 0.6, c.y), held_pane());
    }

    #[test]
    fn a_held_button_sinks_inward() {
        let mut t = TouchTracker::new(W, H);
        let c = t.layout().confirm;
        let idle = drawn(&t);
        t.press(1, c.x, c.y);
        let held = drawn(&t);
        // The idle rim is at the radius; the held button has sunk to 0.94 of it and shows only
        // its halo there.
        let across = |pixels: &[u32], from: f64| {
            (0..8)
                .map(|i| at(pixels, c.x + from + f64::from(i) * 0.25, c.y))
                .max()
                .unwrap()
        };
        let idle_rim = across(&idle, c.radius - 1.5);
        let held_there = at(&held, c.x + c.radius - 0.5, c.y);
        assert_eq!(held_there, blend_pixel(BACKDROP, HELD_GLOW));
        assert!(
            idle_rim > held_there,
            "{idle_rim:#x} against {held_there:#x}"
        );
        // The held rim is at 0.94 of the radius, bright.
        let rim = at(&held, c.x + c.radius * 0.94 - 0.5, c.y);
        assert!(rim > held_pane(), "the held rim is bright: {rim:#x}");
    }

    #[test]
    fn the_press_halo_reaches_past_the_rim_and_stays_inside_the_reach() {
        let mut t = TouchTracker::new(W, H);
        let c = t.layout().confirm;
        t.press(1, c.x, c.y);
        let pixels = drawn(&t);
        assert_eq!(
            at(&pixels, c.x + c.radius * 1.1, c.y),
            blend_pixel(BACKDROP, HELD_GLOW)
        );
        assert_eq!(at(&pixels, c.x + c.radius * 1.25, c.y), BACKDROP);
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
        assert_eq!(at_opacity(0.5), idle_pane());
        // Fully opaque doubles the fills' alphas, a tenth is a fifth of them.
        let alpha = |factor: f32| {
            let scaled = |rgba: [u8; 4]| {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let a = (f32::from(rgba[3]) * factor).round() as u8;
                [rgba[0], rgba[1], rgba[2], a]
            };
            blend_pixel(
                blend_pixel(BACKDROP, scaled(IDLE_FILL)),
                scaled(IDLE_INNER_FILL),
            )
        };
        assert_eq!(at_opacity(1.0), alpha(2.0));
        assert_eq!(at_opacity(0.1), alpha(0.2));
        assert!(at_opacity(1.0) > at_opacity(0.5));
        assert!(at_opacity(0.5) > at_opacity(0.1));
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
        // The octagon fills the corners the cross leaves empty, and the joystick is round.
        let corner = |style: DpadStyle, scale: f64| {
            let t = styled(style);
            let d = t.layout().dpad;
            let spot = d.radius * scale;
            at(&drawn(&t), d.x + spot, d.y + spot)
        };
        assert_eq!(corner(DpadStyle::Cross4Way, 0.6), BACKDROP);
        assert_ne!(corner(DpadStyle::Octagon8Way, 0.6), BACKDROP);
        assert_ne!(corner(DpadStyle::Joystick, 0.6), BACKDROP);
        // 0.72 of the radius along both axes is 1.02 from the middle: outside the round base
        // and the octagon (circumradius 1.0, but at 45 degrees its facet is at 0.92).
        assert_eq!(corner(DpadStyle::Joystick, 0.72), BACKDROP);
        assert_eq!(corner(DpadStyle::Octagon8Way, 0.72), BACKDROP);
    }

    #[test]
    fn the_octagon_lights_the_sector_that_is_held() {
        let sector_probe = |t: &TouchTracker, degrees: f64| {
            let d = t.layout().dpad;
            let angle = f64::to_radians(degrees);
            // Between the hub and the glyphs, in the middle of the sector.
            let reach = d.radius * 0.53;
            at(
                &drawn(t),
                d.x + angle.cos() * reach,
                d.y + angle.sin() * reach,
            )
        };
        let idle = styled(DpadStyle::Octagon8Way);
        for (held_degrees, sector) in [(0.0, 0), (45.0, 1), (90.0, 2), (225.0, 5), (315.0, 7)] {
            let t = touched(DpadStyle::Octagon8Way, held_degrees, 0.8);
            for other in 0..8 {
                let degrees = f64::from(other) * 45.0;
                let lit = sector_probe(&t, degrees);
                let quiet = sector_probe(&idle, degrees);
                if other == sector {
                    assert!(lit > quiet, "sector {other} lights: {lit:#x} {quiet:#x}");
                    assert_eq!(lit, blend_pixel(idle_pane_of(&idle, degrees), HELD_FILL));
                } else {
                    assert_eq!(lit, quiet, "sector {other} stays dark for {sector}");
                }
            }
        }
    }

    /// What the octagon's glass looks like in the middle of the sector at `degrees` before
    /// anything lights it.
    fn idle_pane_of(idle: &TouchTracker, degrees: f64) -> u32 {
        let d = idle.layout().dpad;
        let angle = f64::to_radians(degrees);
        let reach = d.radius * 0.53;
        at(
            &drawn(idle),
            d.x + angle.cos() * reach,
            d.y + angle.sin() * reach,
        )
    }

    #[test]
    fn the_octagon_marks_cardinal_facets_with_chevrons_and_diagonal_ones_with_pips() {
        let t = styled(DpadStyle::Octagon8Way);
        let pixels = drawn(&t);
        let d = t.layout().dpad;
        let plain = idle_pane();
        let marked = |degrees: f64, reach: f64| {
            let angle = f64::to_radians(degrees);
            at(
                &pixels,
                d.x + angle.cos() * d.radius * reach,
                d.y + angle.sin() * d.radius * reach,
            )
        };
        for degrees in [0.0, 90.0, 180.0, 270.0] {
            assert!(
                marked(degrees, 0.78 + 0.085) > plain,
                "chevron at {degrees}"
            );
        }
        for degrees in [45.0, 135.0, 225.0, 315.0] {
            assert!(marked(degrees, 0.72) > plain, "pip at {degrees}");
            // Pips are small: a quarter of the radius further along the facet is bare glass.
            assert_eq!(
                marked(degrees + 14.0, 0.72),
                plain,
                "beside the pip at {degrees}"
            );
        }
    }

    #[test]
    fn a_diagonal_lights_one_wedge_between_two_cardinals() {
        let diagonal = touched(DpadStyle::Octagon8Way, 135.0, 0.8);
        let cardinal = touched(DpadStyle::Octagon8Way, 90.0, 0.8);
        let (a, b) = (drawn(&diagonal), drawn(&cardinal));
        assert_ne!(a, b);
        let d = diagonal.layout().dpad;
        let probe = |pixels: &[u32], degrees: f64| {
            let angle = f64::to_radians(degrees);
            at(
                pixels,
                d.x + angle.cos() * d.radius * 0.53,
                d.y + angle.sin() * d.radius * 0.53,
            )
        };
        // Down-left is lit by the diagonal, and down alone is not.
        assert!(probe(&a, 135.0) > probe(&b, 135.0));
        assert!(probe(&a, 90.0) < probe(&b, 90.0));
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
    fn polygons_fill_their_inside_and_anti_alias_their_edge() {
        let mut pixels = vec![0u32; 24 * 24];
        let mut canvas = Canvas::new(&mut pixels, 24, 24).unwrap();
        // The same square wound both ways, and a degenerate sliver.
        canvas.polygon(
            &[(4.0, 4.0), (12.0, 4.0), (12.0, 12.0), (4.0, 12.0)],
            [255, 255, 255, 255],
            None,
        );
        canvas.polygon(
            &[(14.0, 14.0), (14.0, 20.0), (20.0, 20.0), (20.0, 14.0)],
            [255, 255, 255, 255],
            None,
        );
        canvas.polygon(
            &[(1.0, 1.0), (1.0, 1.0), (2.0, 2.0)],
            [255, 255, 255, 255],
            None,
        );
        canvas.polygon(&[(1.0, 1.0)], [255, 255, 255, 255], None);
        let at = |x: usize, y: usize| pixels[y * 24 + x] & 0xFF;
        assert_eq!(at(8, 8), 0xFF);
        assert_eq!(at(17, 17), 0xFF);
        assert_eq!(at(2, 20), 0);
        // A triangle's slanted edge blends.
        let mut tri = vec![0u32; 24 * 24];
        Canvas::new(&mut tri, 24, 24).unwrap().polygon(
            &[(2.0, 2.0), (22.0, 2.0), (2.0, 22.0)],
            [255, 255, 255, 255],
            None,
        );
        let edge: Vec<u32> = (0..24).map(|x| tri[12 * 24 + x] & 0xFF).collect();
        assert!(edge.iter().any(|v| (1..0xFF).contains(v)), "{edge:?}");
        assert_eq!(edge[3], 0xFF);
        assert_eq!(edge[20], 0);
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
}
