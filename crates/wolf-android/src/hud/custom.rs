//! The player's own touch layout drawn as the standard pad is: the D-pad in the player's style,
//! and buttons as circles or pills with the standard pad's glyph or their own label
//! ([`super::custom_glyph`]), lit in amber while held or latched.

use wolf_host::DpadStyle;

use super::{
    AMBER, AMBER_FILL, AMBER_GLOW, Canvas, DISC_FILL, DISC_RIM, DpadView, Glyph, HALO, INK,
    PRESS_DEPTH, custom_glyph, draw_button, draw_dpad_at, draw_glyph, px,
};
use crate::input::{Circle, PadItem, PadItemKind};

/// How wide the cell of a label's glyph is, in the font's pixels.
const FONT_CELL: f64 = 8.0;
/// The tallest a label may stand, as a share of the button's height.
const LABEL_HEIGHT: f64 = 0.5;
/// The widest a label may run, as a share of the button's width.
const LABEL_WIDTH: f64 = 0.78;

/// A control of the layout as it is drawn now.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ItemView {
    /// The control, placed.
    pub item: PadItem,
    /// A button is held or latched.
    pub active: bool,
    /// What the standard translucency is multiplied by for this control: its own opacity, else the
    /// player's pad opacity.
    pub alpha: f32,
    /// The arrows held and the knob's pull, for the directional control.
    pub dpad: DpadView,
}

/// Draws `items` back to front, each at its own opacity; the D-pad in `style`.
pub(crate) fn draw_items(canvas: &mut Canvas, items: &[ItemView], style: DpadStyle) {
    for view in items {
        draw_item(canvas, view, style);
    }
}

/// Draws one control at its own opacity.
pub(crate) fn draw_item(canvas: &mut Canvas, view: &ItemView, style: DpadStyle) {
    canvas.set_alpha(view.alpha);
    let item = &view.item;
    match &item.kind {
        PadItemKind::Dpad => draw_dpad_at(canvas, &item.circle, style, &view.dpad),
        PadItemKind::Button { target, label, .. } => {
            let glyph = custom_glyph(*target, label);
            if item.half_width > item.circle.radius {
                draw_pill(canvas, item, glyph, label, view.active);
            } else {
                draw_round(canvas, item.circle, glyph, label, view.active);
            }
        }
    }
}

/// A round button: the standard button with its glyph, or a label in its place.
fn draw_round(
    canvas: &mut Canvas,
    circle: Circle,
    glyph: Option<Glyph>,
    label: &str,
    active: bool,
) {
    draw_button(canvas, circle, glyph, active);
    if glyph.is_none() {
        let radius = if active {
            circle.radius * PRESS_DEPTH
        } else {
            circle.radius
        };
        canvas.label(
            label,
            (circle.x, circle.y),
            (radius * 2.0, radius * 2.0),
            INK,
        );
    }
}

/// An island: a wide capsule with a glyph or a label, lit like a round button.
fn draw_pill(canvas: &mut Canvas, item: &PadItem, glyph: Option<Glyph>, label: &str, active: bool) {
    let Circle { x, y, radius } = item.circle;
    let half = item.half_width;
    let rect = |grow: f64| {
        (
            px(x - half - grow),
            px(y - radius - grow),
            px(x + half + grow),
            px(y + radius + grow),
        )
    };
    if active {
        let halo = radius * (HALO - 1.0);
        canvas.capsule(rect(halo), AMBER_GLOW, None);
        let body = (
            px(x - half * PRESS_DEPTH),
            px(y - radius * PRESS_DEPTH),
            px(x + half * PRESS_DEPTH),
            px(y + radius * PRESS_DEPTH),
        );
        canvas.capsule(body, AMBER_FILL, Some(AMBER));
    } else {
        canvas.capsule(rect(0.0), DISC_FILL, Some(DISC_RIM));
    }
    if let Some(glyph) = glyph {
        let radius = if active { radius * PRESS_DEPTH } else { radius };
        draw_glyph(canvas, (x, y), radius, glyph);
    } else {
        canvas.label(label, (x, y), (half * 2.0, radius * 2.0), INK);
    }
}

impl Canvas<'_> {
    /// Draws `text` centred on `(cx, cy)` in the built-in font, as large as fits a box of
    /// `(width, height)` pixels, its edges smoothed.
    pub(super) fn label(
        &mut self,
        text: &str,
        (cx, cy): (f64, f64),
        (width, height): (f64, f64),
        rgba: [u8; 4],
    ) {
        let chars: Vec<char> = text.chars().collect();
        if chars.is_empty() {
            return;
        }
        #[allow(clippy::cast_precision_loss)]
        let count = chars.len() as f64;
        // The cell, in screen pixels, that makes the text as wide or as tall as the box allows.
        let cell = (width * LABEL_WIDTH / (count * FONT_CELL))
            .min(height * LABEL_HEIGHT / FONT_CELL)
            .max(1.0);
        let left = cx - count * FONT_CELL * cell / 2.0;
        let top = cy - FONT_CELL * cell / 2.0;
        for (at, c) in chars.into_iter().enumerate() {
            #[allow(clippy::cast_precision_loss)]
            let x = left + at as f64 * FONT_CELL * cell;
            self.glyph_cell(wolf_render::font::glyph(c), (x, top), cell, rgba);
        }
    }

    /// Draws the 8 x 8 bitmap `rows` (bit 0 is the leftmost column) with its top-left at
    /// `(left, top)`, each of its pixels `cell` screen pixels square. The bitmap is sampled
    /// bilinearly and cut at its half level, which rounds the corners of the strokes.
    fn glyph_cell(&mut self, rows: &[u8; 8], (left, top): (f64, f64), cell: f64, rgba: [u8; 4]) {
        let lit = |col: i32, row: i32| -> f64 {
            let in_cell = (0..8).contains(&col) && (0..8).contains(&row);
            #[allow(clippy::cast_sign_loss)]
            let on = in_cell && rows[row as usize] & (1 << col) != 0;
            f64::from(u8::from(on))
        };
        for y in px(top) - 1..=px(top + FONT_CELL * cell) + 1 {
            for x in px(left) - 1..=px(left + FONT_CELL * cell) + 1 {
                // The bitmap's coordinates of the pixel's middle, its own pixel centres at whole
                // numbers.
                let u = (f64::from(x) + 0.5 - left) / cell - 0.5;
                let v = (f64::from(y) + 0.5 - top) / cell - 0.5;
                let (fu, fv) = (u - u.floor(), v - v.floor());
                #[allow(clippy::cast_possible_truncation)]
                let (col, row) = (u.floor() as i32, v.floor() as i32);
                let level = lit(col, row) * (1.0 - fu) * (1.0 - fv)
                    + lit(col + 1, row) * fu * (1.0 - fv)
                    + lit(col, row + 1) * (1.0 - fu) * fv
                    + lit(col + 1, row + 1) * fu * fv;
                let coverage = ((level - 0.3) / 0.4).clamp(0.0, 1.0);
                self.paint(x, y, rgba, coverage);
            }
        }
    }
}
