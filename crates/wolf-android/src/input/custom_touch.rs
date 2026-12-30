//! The player's own touch layout ([`TouchControlSpec`]s of `controls.toml`) turned into screen
//! geometry: where each control sits on a window, how big it is, and which finger lands on it.
//!
//! A spec places the *centre* of its control at the offset `(nx, ny)` from its anchor, in screen
//! widths and heights, and the placement is held inside the screen by the control's own extent,
//! so a layout made on one window fits any other aspect ratio. This module knows nothing of
//! fingers that are down or buttons that are latched: the [`TouchTracker`](super::TouchTracker)
//! keeps those and asks this module only "where" and "what is under here".

use wolf_host::custom_controls::{
    AnchorCorner, ButtonBehavior, ButtonShape, ControlTarget, OrientationLayout, TouchControlKind,
    TouchControlSpec,
};

use super::{BUTTON_HIT, BUTTON_RADIUS, Circle, DPAD_RADIUS, MARGIN, MAX_UNIT, PadOptions};

/// An island's half length, in button radii: wider than the circle it stands in for.
pub const PILL_HALF_LENGTH: f64 = 1.8;
/// An island's half height, in button radii.
pub const PILL_HALF_HEIGHT: f64 = 0.8;
/// How much of the margin a control keeps from the screen's edge, as a share of it.
const EDGE_INSET: f64 = 0.5;

/// What a placed control is.
#[derive(Debug, Clone, PartialEq)]
pub enum PadItemKind {
    /// The directional control.
    Dpad,
    /// A button.
    Button {
        /// What it presses.
        target: ControlTarget,
        /// Held while touched, or latched by each tap.
        behavior: ButtonBehavior,
        /// The text on it.
        label: String,
        /// Its shape.
        shape: ButtonShape,
    },
}

/// One control of the layout, placed on a window.
#[derive(Debug, Clone, PartialEq)]
pub struct PadItem {
    /// The control's id within its layout.
    pub id: u32,
    /// What it is.
    pub kind: PadItemKind,
    /// Its middle and its (half) height: the D-pad's and a circle button's radius.
    pub circle: Circle,
    /// How far it reaches to either side of the middle: the radius, or more for an island.
    pub half_width: f64,
    /// The control's own opacity, `None` for the player's pad opacity.
    pub opacity: Option<f32>,
}

impl PadItem {
    /// Whether the item is the directional control.
    pub fn is_dpad(&self) -> bool {
        self.kind == PadItemKind::Dpad
    }

    /// The target and behavior of a button; `None` for the D-pad.
    pub fn button(&self) -> Option<(ControlTarget, ButtonBehavior)> {
        match self.kind {
            PadItemKind::Dpad => None,
            PadItemKind::Button {
                target, behavior, ..
            } => Some((target, behavior)),
        }
    }

    /// The distance a finger at `(x, y)` is from the item's body: 0 inside it. An island is a
    /// capsule, so its distance is that to the segment between its two end centres, less the
    /// end radius.
    fn gap(&self, x: f64, y: f64) -> f64 {
        let (dx, dy) = ((x - self.circle.x).abs(), (y - self.circle.y).abs());
        let reach = (self.half_width - self.circle.radius).max(0.0);
        ((dx - reach).max(0.0).hypot(dy) - self.circle.radius).max(0.0)
    }

    /// Whether a finger at `(x, y)` is on the item.
    pub fn contains(&self, x: f64, y: f64) -> bool {
        self.gap(x, y) <= 0.0
    }

    /// The pixels the item's drawing, halo and ring included, can touch, as
    /// `(left, top, right, bottom)`: `slack` more than its body on every side.
    pub fn bounds(&self, reach: f64) -> (f64, f64, f64, f64) {
        let (x, y) = (self.circle.x, self.circle.y);
        let (hx, hy) = (self.half_width * reach, self.circle.radius * reach);
        (x - hx, y - hy, x + hx, y + hy)
    }
}

/// The controls of a layout, placed on a window.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CustomPad {
    items: Vec<PadItem>,
}

/// The side of the shorter edge the controls are sized from.
fn unit_of(width: f64, height: f64) -> f64 {
    width.min(height).min(MAX_UNIT)
}

/// The point of the screen `anchor` is, and the signs its offsets run along.
fn anchor_point(anchor: AnchorCorner, width: f64, height: f64) -> ((f64, f64), (f64, f64)) {
    match anchor {
        AnchorCorner::TopLeft => ((0.0, 0.0), (1.0, 1.0)),
        AnchorCorner::TopRight => ((width, 0.0), (-1.0, 1.0)),
        AnchorCorner::BottomLeft => ((0.0, height), (1.0, -1.0)),
        AnchorCorner::BottomRight => ((width, height), (-1.0, -1.0)),
        AnchorCorner::Center => ((width / 2.0, height / 2.0), (1.0, 1.0)),
    }
}

/// `value` held in `[low, high]`, or at the middle when there is no room (`low > high`).
fn held_within(value: f64, low: f64, high: f64) -> f64 {
    if low > high {
        f64::midpoint(low, high)
    } else {
        value.clamp(low, high)
    }
}

/// How a control of `spec` sits against the window: its half extents as `(across, down)`.
fn extent_of(spec: &TouchControlSpec, screen: (u32, u32), options: &PadOptions) -> (f64, f64) {
    let unit = unit_of(f64::from(screen.0), f64::from(screen.1));
    let upright = screen.1 > screen.0;
    let of = |(wide, tall): (f64, f64)| if upright { tall } else { wide };
    let size = options.size_factor() * f64::from(spec.scale);
    match &spec.kind {
        TouchControlKind::Dpad => {
            let radius = unit * of(DPAD_RADIUS) * size;
            (radius, radius)
        }
        TouchControlKind::Button { shape, .. } => {
            let radius = unit * of(BUTTON_RADIUS) * size;
            match shape {
                ButtonShape::Circle => (radius, radius),
                ButtonShape::Pill => (radius * PILL_HALF_LENGTH, radius * PILL_HALF_HEIGHT),
            }
        }
    }
}

/// The middle of `spec` on a `width` x `height` window, held inside it.
pub fn place(spec: &TouchControlSpec, screen: (u32, u32), options: &PadOptions) -> PadItem {
    let (w, h) = (f64::from(screen.0), f64::from(screen.1));
    let unit = unit_of(w, h);
    let (half_width, half_height) = extent_of(spec, screen, options);
    let ((ax, ay), (sx, sy)) = anchor_point(spec.anchor, w, h);
    let inset = unit * MARGIN * EDGE_INSET;
    let x = held_within(
        ax + sx * f64::from(spec.nx) * w,
        half_width + inset,
        w - half_width - inset,
    );
    let y = held_within(
        ay + sy * f64::from(spec.ny) * h,
        half_height + inset,
        h - half_height - inset,
    );
    let kind = match &spec.kind {
        TouchControlKind::Dpad => PadItemKind::Dpad,
        TouchControlKind::Button {
            target,
            behavior,
            label,
            shape,
        } => PadItemKind::Button {
            target: *target,
            behavior: *behavior,
            label: label.clone(),
            shape: *shape,
        },
    };
    PadItem {
        id: spec.id,
        kind,
        circle: Circle {
            x,
            y,
            radius: half_height,
        },
        half_width,
        opacity: spec.opacity,
    }
}

/// The anchor nearest the point `(x, y)` of a `width` x `height` window: the corner of its
/// quadrant, which keeps a control where it was put when the window changes shape.
pub fn nearest_corner(x: f64, y: f64, width: f64, height: f64) -> AnchorCorner {
    match (x < width / 2.0, y < height / 2.0) {
        (true, true) => AnchorCorner::TopLeft,
        (false, true) => AnchorCorner::TopRight,
        (true, false) => AnchorCorner::BottomLeft,
        (false, false) => AnchorCorner::BottomRight,
    }
}

/// The offset `(nx, ny)` from `anchor` that puts a control's middle at `(x, y)` on a
/// `screen` sized window; the inverse of [`place`] before the hold inside the screen.
pub fn offsets_for(anchor: AnchorCorner, screen: (u32, u32), (x, y): (f64, f64)) -> (f32, f32) {
    let (w, h) = (f64::from(screen.0).max(1.0), f64::from(screen.1).max(1.0));
    let ((ax, ay), (sx, sy)) = anchor_point(anchor, w, h);
    #[allow(clippy::cast_possible_truncation)]
    (((x - ax) / (sx * w)) as f32, ((y - ay) / (sy * h)) as f32)
}

impl CustomPad {
    /// The controls of `layout` for a window of `screen` pixels: the portrait list when it is
    /// taller than wide, else the landscape one ([`OrientationLayout::for_screen`]).
    pub fn for_screen(
        layout: &OrientationLayout,
        screen: (u32, u32),
        options: &PadOptions,
    ) -> Self {
        Self {
            items: layout
                .for_screen(screen.0, screen.1)
                .iter()
                .map(|spec| place(spec, screen, options))
                .collect(),
        }
    }

    /// The controls, drawn back to front: the order of the layout.
    pub fn items(&self) -> &[PadItem] {
        &self.items
    }

    /// The control of `id`.
    pub fn item(&self, id: u32) -> Option<&PadItem> {
        self.items.iter().find(|item| item.id == id)
    }

    /// The directional control, when the layout has one.
    pub fn dpad(&self) -> Option<&PadItem> {
        self.items.iter().find(|item| item.is_dpad())
    }

    /// The topmost control (the last of the layout) under a finger at `(x, y)`, the D-pad
    /// not counted: the buttons are hit a little beyond their edge, as the default ones are, and
    /// where two such zones meet the nearer button wins.
    pub fn button_at(&self, x: f64, y: f64) -> Option<&PadItem> {
        self.items
            .iter()
            .filter(|item| !item.is_dpad())
            .filter_map(|item| {
                let slack = item.circle.radius * (BUTTON_HIT - 1.0);
                let gap = item.gap(x, y);
                (gap <= slack).then_some((gap, item))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, item)| item)
    }

    /// The topmost control, D-pad or button, whose body holds the point `(x, y)`: what the
    /// editor selects. A later control of the layout is above an earlier one.
    pub fn topmost_at(&self, x: f64, y: f64) -> Option<&PadItem> {
        self.items.iter().rev().find(|item| item.contains(x, y))
    }
}

#[cfg(test)]
mod tests;
