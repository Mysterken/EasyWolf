// crates/wolf-android/src/hud.rs
//! The on-screen gamepad drawn over the game, straight into softbuffer's
//! `0x00RRGGBB` pixels: a cross-shaped D-pad and four round buttons, white
//! and translucent.

use std::borrow::Cow;

use wolf_core::Direction;
use wolf_render::font::glyph;
use wolf_render::overlay::{FacePaint, face_advance, face_text, face_text_width};

use crate::input::{Circle, HudLayout, TouchControl, TouchTracker};

/// Fill of a control nobody touches, as `(r, g, b, a)`.
const IDLE_FILL: [u8; 4] = [255, 255, 255, 45];
/// One-pixel border of a control nobody touches.
const IDLE_BORDER: [u8; 4] = [255, 255, 255, 90];
/// Fill of a held control.
const HELD_FILL: [u8; 4] = [255, 255, 255, 120];
/// Border of a held control.
const HELD_BORDER: [u8; 4] = [255, 255, 255, 200];
/// The halo around a held control.
const GLOW: [u8; 4] = [255, 255, 255, 40];
/// Button labels.
const LABEL: [u8; 4] = [255, 255, 255, 170];
/// The thin specular ring inside a button's rim that gives it a glass dome.
const SPECULAR: [u8; 4] = [255, 255, 255, 40];
/// The same ring on a held button, brighter as the dome catches the light.
const SPECULAR_HELD: [u8; 4] = [255, 255, 255, 80];

/// The label printed on an action button.
fn label(control: TouchControl) -> char {
    match control {
        TouchControl::Confirm => 'Z',
        TouchControl::Cancel => 'X',
        TouchControl::Sub => 'C',
        TouchControl::Dash => 'D',
        TouchControl::Dpad | TouchControl::GameArea => ' ',
    }
}

/// `v` rounded to a whole pixel; screen coordinates fit an `i32` many times over.
#[allow(clippy::cast_possible_truncation)]
fn px(v: f64) -> i32 {
    v.round() as i32
}

/// `text` if it is at most `room` pixels wide in `font` at `scale`, else as many of its characters
/// as fit with `...` after them.
fn fit_in<'t>(font: &fontdue::Font, text: &'t str, scale: u32, room: f32) -> Cow<'t, str> {
    if face_text_width(font, text, scale) <= room {
        return Cow::Borrowed(text);
    }
    let dots = 3.0 * face_advance(font, '.', scale);
    let mut used = dots;
    let mut shown = String::new();
    for c in text.chars() {
        used += face_advance(font, c, scale);
        if used > room {
            break;
        }
        shown.push(c);
    }
    shown.push_str("...");
    Cow::Owned(shown)
}

/// A pixel buffer `width` x `height`, `0x00RRGGBB`.
pub(crate) struct Canvas<'a> {
    pixels: &'a mut [u32],
    width: i32,
    height: i32,
    /// What every color's alpha is multiplied by: the player's opacity setting over the default.
    alpha: f32,
    /// The face [`Self::text`] draws with; `None` is the built-in 8x8 font.
    font: Option<&'a fontdue::Font>,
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
            font: None,
        })
    }

    /// The canvas drawing [`Self::text`] with `font`, a face of the device; a character it has no
    /// glyph for, or `None`, is drawn by the built-in 8x8 font.
    pub(crate) fn with_font(mut self, font: Option<&'a fontdue::Font>) -> Self {
        self.font = font;
        self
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

    /// Fills the rectangle `[x0, x1) x [y0, y1)`.
    pub(crate) fn fill_rect(&mut self, (x0, y0, x1, y1): (i32, i32, i32, i32), rgba: [u8; 4]) {
        for y in y0.max(0)..y1.min(self.height) {
            for x in x0.max(0)..x1.min(self.width) {
                self.blend(x, y, rgba);
            }
        }
    }

    /// Outlines the rectangle `[x0, x1) x [y0, y1)` one pixel wide.
    pub(crate) fn stroke_rect(&mut self, (x0, y0, x1, y1): (i32, i32, i32, i32), rgba: [u8; 4]) {
        self.fill_rect((x0, y0, x1, y0 + 1), rgba);
        self.fill_rect((x0, y1 - 1, x1, y1), rgba);
        self.fill_rect((x0, y0 + 1, x0 + 1, y1 - 1), rgba);
        self.fill_rect((x1 - 1, y0 + 1, x1, y1 - 1), rgba);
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

    /// Draws `text` with its top-left at `(x, y)`, `scale` being the size of a pixel of the 8x8
    /// font: that font (Latin and Japanese) when the canvas has no face, else the face at
    /// `12 * scale` pixels, the characters advancing by its metrics. Characters that would pass
    /// `right` are cut off, ending in `...` when `text` is cut.
    pub(crate) fn text(
        &mut self,
        (x, y): (i32, i32),
        text: &str,
        scale: i32,
        right: i32,
        rgba: [u8; 4],
    ) {
        if let Some(font) = self.font {
            self.face_text(font, (x, y), text, scale, right, rgba);
            return;
        }
        let cell = 8 * scale;
        let fits = usize::try_from((right - x).max(0) / cell).unwrap_or(0);
        let chars: Vec<char> = text.chars().collect();
        let shown: Vec<char> = if chars.len() <= fits {
            chars
        } else {
            let keep = fits.saturating_sub(3);
            chars
                .into_iter()
                .take(keep)
                .chain("...".chars().take(fits))
                .collect()
        };
        for (index, c) in (0i32..).zip(shown) {
            self.glyph(x + index * cell + cell / 2, y + cell / 2, c, scale, rgba);
        }
    }

    /// [`Self::text`] in `font`.
    fn face_text(
        &mut self,
        font: &fontdue::Font,
        (x, y): (i32, i32),
        text: &str,
        scale: i32,
        right: i32,
        rgba: [u8; 4],
    ) {
        let unit = u32::try_from(scale.max(1)).unwrap_or(1);
        let room = (right - x).max(0) as f32;
        let shown = fit_in(font, text, unit, room);
        face_text(font, &shown, x, y, unit, |paint| match paint {
            FacePaint::Coverage {
                x: px,
                y: py,
                alpha,
            } => {
                if px < right {
                    let covered = u32::from(rgba[3]) * u32::from(alpha) / 255;
                    let covered = u8::try_from(covered).unwrap_or(u8::MAX);
                    self.blend(px, py, [rgba[0], rgba[1], rgba[2], covered]);
                }
            }
            FacePaint::Fallback { c, x: left } => {
                // A bitmap glyph is drawn whole or not at all.
                if left + 8 * scale <= right {
                    self.glyph(left + 4 * scale, y + 4 * scale, c, scale, rgba);
                }
            }
        });
    }

    /// Draws `c` in the 8x8 font, each font pixel `scale` pixels wide, centered on `(cx, cy)`.
    pub(crate) fn glyph(&mut self, cx: i32, cy: i32, c: char, scale: i32, rgba: [u8; 4]) {
        let (left, top) = (cx - 4 * scale, cy - 4 * scale);
        for (row, bits) in (0i32..).zip(glyph(c)) {
            for col in 0i32..8 {
                if bits & (1 << col) != 0 {
                    let origin = (left + col * scale, top + row * scale);
                    self.fill_rect(
                        (origin.0, origin.1, origin.0 + scale, origin.1 + scale),
                        rgba,
                    );
                }
            }
        }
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
        tracker.dpad_direction(),
        |control| tracker.is_held(control),
    );
}

/// Draws the D-pad and the four buttons of `layout` on `canvas`: the D-pad
/// arm toward `dpad` lit, and the buttons `held` reports lit. The canvas may
/// be a window of the screen, with `layout` moved to match; the GPU
/// presenter draws each cluster on a canvas of its own.
pub(crate) fn draw_controls(
    canvas: &mut Canvas,
    layout: &HudLayout,
    dpad: Option<Direction>,
    held: impl Fn(TouchControl) -> bool,
) {
    draw_dpad(canvas, layout, dpad);
    for control in TouchControl::BUTTONS {
        if let Some(circle) = layout.button(control) {
            draw_button(canvas, circle, label(control), held(control));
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

fn draw_dpad(canvas: &mut Canvas, layout: &HudLayout, held: Option<Direction>) {
    let dpad = &layout.dpad;
    let glow = px(dpad.radius * 0.05);
    for direction in [
        Direction::Up,
        Direction::Down,
        Direction::Left,
        Direction::Right,
    ] {
        // A rounded capsule per arm.
        let rect = arm(dpad, direction);
        let (fill, border) = if held == Some(direction) {
            let (x0, y0, x1, y1) = rect;
            canvas.capsule((x0 - glow, y0 - glow, x1 + glow, y1 + glow), GLOW, None);
            (HELD_FILL, HELD_BORDER)
        } else {
            (IDLE_FILL, IDLE_BORDER)
        };
        canvas.capsule(rect, fill, Some(border));

        // The chevron etched near the arm's tip, pointing outward.
        let (ox, oy) = outward(direction);
        let (nx, ny) = (-oy, ox);
        let (mid_x, mid_y) = (
            dpad.x + ox * dpad.radius * 0.78,
            dpad.y + oy * dpad.radius * 0.78,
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
        canvas.line(tip, wing(1.0), width, border);
        canvas.line(tip, wing(-1.0), width, border);
    }
    // The hub where the arms meet: a round concavity.
    let half = dpad.radius * 0.25;
    canvas.disc(dpad.x, dpad.y, half * 1.1, IDLE_FILL, Some(IDLE_BORDER));
}

fn draw_button(canvas: &mut Canvas, circle: Circle, label: char, held: bool) {
    let (fill, border, specular) = if held {
        canvas.disc(circle.x, circle.y, circle.radius * 1.15, GLOW, None);
        (HELD_FILL, HELD_BORDER, SPECULAR_HELD)
    } else {
        (IDLE_FILL, IDLE_BORDER, SPECULAR)
    };
    canvas.disc(circle.x, circle.y, circle.radius, fill, Some(border));
    // The glass dome: a thin bright ring just inside the rim.
    canvas.ring(circle.x, circle.y, circle.radius * 0.85, 1.0, specular);
    let scale = px(circle.radius / 6.0).max(1);
    canvas.glyph(px(circle.x), px(circle.y), label, scale, LABEL);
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
    fn idle_controls_are_translucent_white() {
        let t = TouchTracker::new(W, H);
        let pixels = drawn(&t);
        let c = t.layout().confirm;
        // The disc's middle is the idle fill over the backdrop (the label may
        // cover the exact center, so sample beside it).
        let sample = at(&pixels, c.x + c.radius * 0.6, c.y);
        assert_eq!(sample, blend_pixel(BACKDROP, IDLE_FILL));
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
        assert_eq!(at(&held, beside.0, beside.1), {
            let glow = blend_pixel(BACKDROP, GLOW);
            blend_pixel(glow, HELD_FILL)
        });
        assert!(at(&held, beside.0, beside.1) > at(&idle, beside.0, beside.1));
        // The halo reaches past the idle button's edge.
        let halo = (c.x + c.radius * 1.06, c.y);
        assert_eq!(at(&idle, halo.0, halo.1), BACKDROP);
        assert_eq!(at(&held, halo.0, halo.1), blend_pixel(BACKDROP, GLOW));
        // The other buttons are unchanged.
        let other = t.layout().dash;
        let probe = (other.x + other.radius * 0.6, other.y);
        assert_eq!(at(&held, probe.0, probe.1), at(&idle, probe.0, probe.1));
    }

    #[test]
    fn each_button_is_labeled() {
        let t = TouchTracker::new(W, H);
        let pixels = drawn(&t);
        for control in TouchControl::BUTTONS {
            let c = t.layout().button(control).unwrap();
            let bright = blend_pixel(blend_pixel(BACKDROP, IDLE_FILL), LABEL);
            let found = (-8..=8).any(|dy| {
                (-8..=8).any(|dx| {
                    at(&pixels, c.x + f64::from(dx), c.y + f64::from(dy)) == bright
                        || at(
                            &pixels,
                            c.x + f64::from(dx) * 2.0,
                            c.y + f64::from(dy) * 2.0,
                        ) == bright
                })
            });
            assert!(found, "{control:?} has a label");
        }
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
        let glow_then_held = blend_pixel(blend_pixel(BACKDROP, GLOW), HELD_FILL);
        assert_eq!(inside(Direction::Right), glow_then_held);
        for other in [Direction::Up, Direction::Down, Direction::Left] {
            assert_eq!(inside(other), blend_pixel(BACKDROP, IDLE_FILL), "{other:?}");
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
        let plain = blend_pixel(BACKDROP, IDLE_FILL);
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
        let fill = blend_pixel(BACKDROP, IDLE_FILL);
        let ring_value = |pixels: &[u32]| {
            (-1..=1)
                .map(|dx| at(pixels, c.x + c.radius * 0.85 + f64::from(dx), c.y))
                .max()
                .unwrap()
        };
        let idle = ring_value(&drawn(&t));
        assert!(idle > fill, "the ring is brighter than the dome");
        assert!(
            idle < blend_pixel(fill, [255, 255, 255, 120]),
            "but still faint"
        );
        t.press(1, c.x, c.y);
        let held_pixels = drawn(&t);
        let held_fill = blend_pixel(blend_pixel(BACKDROP, GLOW), HELD_FILL);
        let held = ring_value(&held_pixels);
        assert!(held > held_fill, "the held dome keeps its ring");
        // Between the label and the ring the dome is the plain fill.
        assert_eq!(at(&held_pixels, c.x + c.radius * 0.6, c.y), held_fill);
    }

    #[test]
    fn the_press_halo_reaches_past_the_rim_and_stays_inside_the_reach() {
        let mut t = TouchTracker::new(W, H);
        let c = t.layout().confirm;
        t.press(1, c.x, c.y);
        let pixels = drawn(&t);
        assert_eq!(
            at(&pixels, c.x + c.radius * 1.1, c.y),
            blend_pixel(BACKDROP, GLOW)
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
        assert_eq!(at_opacity(0.5), blend_pixel(BACKDROP, IDLE_FILL));
        // Fully opaque doubles the fill's alpha, a tenth is a fifth of it.
        let alpha = |factor: f32| {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let a = (f32::from(IDLE_FILL[3]) * factor).round() as u8;
            blend_pixel(BACKDROP, [255, 255, 255, a])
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

    fn test_face() -> fontdue::Font {
        fontdue::Font::from_bytes(
            wolf_render::test_font::synthetic_font("Test Sans"),
            fontdue::FontSettings::default(),
        )
        .unwrap()
    }

    fn text_on_canvas(
        face: Option<&fontdue::Font>,
        text: &str,
        scale: i32,
        right: i32,
    ) -> Vec<u32> {
        let mut pixels = vec![0u32; 96 * 32];
        let mut canvas = Canvas::new(&mut pixels, 96, 32).unwrap().with_font(face);
        canvas.text((2, 2), text, scale, right, [255, 255, 255, 255]);
        pixels
    }

    #[test]
    fn a_face_draws_smooth_text() {
        let face = test_face();
        let smooth = text_on_canvas(Some(&face), "mi", 2, 96);
        let blocky = text_on_canvas(None, "mi", 2, 96);
        assert_ne!(smooth, blocky);
        // The edges of the face's glyphs are partly covered; the bitmap font paints whole pixels.
        let partial = |pixels: &[u32]| pixels.iter().any(|&p| p != 0 && p != 0x00FF_FFFF);
        assert!(partial(&smooth));
        assert!(!partial(&blocky));
    }

    #[test]
    fn a_character_the_face_lacks_is_drawn_by_the_bitmap_font() {
        let face = test_face();
        assert_eq!(
            text_on_canvas(Some(&face), "Z", 2, 96),
            text_on_canvas(None, "Z", 2, 96)
        );
    }

    #[test]
    fn face_text_stops_at_the_right_edge() {
        let face = test_face();
        let pixels = text_on_canvas(Some(&face), "mmmm", 2, 20);
        let beyond = (0..32usize).any(|y| (20..96usize).any(|x| pixels[y * 96 + x] != 0));
        assert!(!beyond);
        assert!(pixels.iter().any(|&p| p != 0), "what fits is drawn");
    }

    #[test]
    fn text_too_wide_for_its_room_ends_in_dots() {
        let face = test_face();
        assert_eq!(fit_in(&face, "mi", 1, 20.0), "mi");
        // 'm' is 9.6 pixels, the dots (no glyph in the face: the 8-pixel cell) 24 in all.
        assert_eq!(fit_in(&face, "mmmm", 1, 35.0), "m...");
        assert_eq!(fit_in(&face, "mmmm", 1, 10.0), "...");
    }
}
