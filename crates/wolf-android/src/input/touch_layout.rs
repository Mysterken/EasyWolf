//! Where a pack's `[controls.touch_layout]` puts the D-pad and the action buttons: the offsets
//! (a fraction of the unit, `x` toward the centre of the screen, `y` upward from the bottom edge,
//! mirrored for a left-handed player) and the shape of the button cluster (`Diamond`, `Arc`,
//! `Row`). Pure arithmetic on pixels; [`super::HudLayout::with_options`] feeds it.

use wolf_host::pack_config::{ButtonArrangement, TouchLayoutConfig};

use super::{BUTTON_RADIUS, DIAMOND_ARM, DPAD_RADIUS, MAX_UNIT};

/// The action buttons' centres, in the order of `TouchControl::BUTTONS`: Confirm, Cancel, Sub,
/// Dash.
pub(super) type ButtonCentres = [(f64, f64); 4];

/// How far the buttons of an arc sit from its pivot, in button spacings.
const ARC_RADIUS: f64 = 2.6;
/// The arc's buttons, as angles from the bottom edge (0) to the right edge (90) around the
/// pivot, for Confirm, Cancel, Sub and Dash.
const ARC_DEGREES: [f64; 4] = [30.0, 0.0, 90.0, 60.0];
/// The distance between neighbours of a row, in button spacings (a little over touching).
const ROW_PITCH: f64 = 1.1;

/// Where the pad and the diamond rest before a pack's offsets, for a right-handed player: the
/// design's places on a phone of 390 logical pixels across.
#[derive(Debug, Clone, Copy)]
pub(super) struct Places {
    /// The length the fractions below are of: the shorter side, up to [`MAX_UNIT`].
    pub unit: f64,
    /// The D-pad's middle.
    pub dpad: (f64, f64),
    /// The diamond's middle.
    pub buttons: (f64, f64),
    pub dpad_radius: f64,
    pub button_radius: f64,
    /// The gap between an arc or a row and the screen's edges.
    pub margin: f64,
}

impl Places {
    /// The places in a `width` x `height` window at `size` times the standard size. Controls too
    /// wide to stand side by side are made as small as it takes.
    pub(super) fn of(width: f64, height: f64, size: f64) -> Self {
        let unit = width.min(height).min(MAX_UNIT);
        let upright = height > width;
        let of = |(wide, tall): (f64, f64)| if upright { tall } else { wide } * unit;
        // From the edges to the D-pad's and the diamond's outer rim, and how high their middles
        // sit upright.
        let (left, right) = (
            of((11.0 / 390.0, 17.0 / 390.0)),
            of((9.0 / 390.0, 12.0 / 390.0)),
        );
        let (dpad, button) = (of(DPAD_RADIUS), of(BUTTON_RADIUS));
        let reach = button * (DIAMOND_ARM + 1.0);
        let shrink = ((width - left - right) / (2.0 * (dpad + reach) * size)).min(1.0);
        let size = size * shrink;
        let (dpad_radius, button_radius) = (dpad * size, button * size);
        let reach = button_radius * (DIAMOND_ARM + 1.0);
        let (dpad_y, buttons_y) = if upright {
            // Lower on a short screen, so a 4:3 game in its middle stays clear.
            let under_game = height / 2.0 - width * 3.0 / 8.0 - reach;
            let lift = under_game
                .max(reach + unit * 12.0 / 390.0)
                .min(unit * 120.0 / 390.0);
            (height - lift, height - lift)
        } else {
            (
                height - unit * 12.0 / 390.0 - dpad_radius,
                height - unit * 10.0 / 390.0 - reach,
            )
        };
        Self {
            unit,
            dpad: (left + dpad_radius, dpad_y.min(height - dpad_radius)),
            buttons: (width - right - reach, buttons_y.min(height - reach)),
            dpad_radius,
            button_radius,
            margin: unit * 11.0 / 390.0,
        }
    }
}

/// What the placement of the controls needs of the window and the settings.
#[derive(Debug, Clone, Copy)]
pub(super) struct Frame {
    pub width: f64,
    pub height: f64,
    /// The gap between a control and the screen edge.
    pub margin: f64,
    /// The buttons' radius.
    pub radius: f64,
    /// Twice the radius: the arc's and the row's unit.
    pub spacing: f64,
    /// From the diamond's middle to each of its buttons.
    pub arm: f64,
    pub left_handed: bool,
    /// Confirm and Cancel stand in each other's place.
    pub confirm_right: bool,
}

impl Frame {
    /// `+1` for a right-handed player (buttons on the right, moving inward is moving left).
    fn side(&self) -> f64 {
        if self.left_handed { -1.0 } else { 1.0 }
    }
}

/// `value` moved to `target` but kept inside `lo..=hi`, and never farther out than `home`, the
/// place the control has with no offset: a layout that already overflows the screen (the biggest
/// scale on a small one) is not made worse, and with no offset it is exactly `home`.
fn fit(target: f64, home: f64, lo: f64, hi: f64) -> f64 {
    target.clamp(lo.min(home), hi.max(home))
}

/// The D-pad's centre: `home` moved by `config.dpad_offset`, its whole circle kept on screen.
pub(super) fn place_dpad(
    frame: &Frame,
    config: &TouchLayoutConfig,
    unit: f64,
    home: (f64, f64),
    radius: f64,
) -> (f64, f64) {
    let [ox, oy] = config.dpad_offset.map(f64::from);
    // The D-pad sits on the left (right-handed): toward the centre is toward the right.
    let x = home.0 + ox * unit * frame.side();
    let y = home.1 - oy * unit;
    (
        fit(x, home.0, radius, frame.width - radius),
        fit(y, home.1, radius, frame.height - radius),
    )
}

/// The four buttons' centres. `diamond_centre` is the middle of the diamond, which the classic
/// layout puts a margin and an arm from the corner; the arc and the row hang from the corner
/// itself. `config.buttons_offset` moves the cluster as a whole, and it is kept on screen.
pub(super) fn place_buttons(
    frame: &Frame,
    config: &TouchLayoutConfig,
    unit: f64,
    diamond_centre: (f64, f64),
) -> ButtonCentres {
    let (anchor, mut offsets) = cluster(frame, config.button_arrangement, diamond_centre);
    if frame.confirm_right {
        offsets.swap(0, 1);
    }
    let [ox, oy] = config.buttons_offset.map(f64::from);
    // The buttons sit on the right (right-handed): toward the centre is toward the left.
    let moved = (anchor.0 - ox * unit * frame.side(), anchor.1 - oy * unit);
    let (min_x, max_x, min_y, max_y) = offsets.iter().fold(
        (f64::MAX, f64::MIN, f64::MAX, f64::MIN),
        |(a, b, c, d), &(x, y)| (a.min(x), b.max(x), c.min(y), d.max(y)),
    );
    let r = frame.radius;
    let x = fit(moved.0, anchor.0, r - min_x, frame.width - r - max_x);
    let y = fit(moved.1, anchor.1, r - min_y, frame.height - r - max_y);
    offsets.map(|(dx, dy)| (x + dx, y + dy))
}

/// Where the cluster of `arrangement` hangs from, and each button's offset from there.
fn cluster(
    frame: &Frame,
    arrangement: ButtonArrangement,
    diamond_centre: (f64, f64),
) -> ((f64, f64), ButtonCentres) {
    let s = frame.spacing;
    // The bottom corner of the player's thumb: a button's radius and a margin from both edges.
    let inset = frame.margin + frame.radius;
    let corner_x = if frame.left_handed {
        inset
    } else {
        frame.width - inset
    };
    let corner = (corner_x, frame.height - inset);
    // Inward is toward the other side of the screen: left for the right-handed.
    let inward = -frame.side();
    match arrangement {
        // Confirm below, Cancel to the right, Sub above, and Dash to the left: it is held while
        // walking, so it stands beside Confirm.
        ButtonArrangement::Diamond => {
            let a = frame.arm;
            (diamond_centre, [(0.0, a), (a, 0.0), (0.0, -a), (-a, 0.0)])
        }
        ButtonArrangement::Arc => {
            let arm = ARC_RADIUS * s;
            let at = |degrees: f64| {
                let angle = degrees.to_radians();
                (inward * arm * angle.cos(), -arm * angle.sin())
            };
            // The arc swings from the bottom edge, inward of the corner, up the side: flat at
            // 0 degrees, along the edge at 90.
            (corner, ARC_DEGREES.map(at))
        }
        ButtonArrangement::Row => {
            let pitch = ROW_PITCH * s;
            let at = |index: f64| (inward * pitch * index, 0.0);
            (corner, [at(0.0), at(1.0), at(2.0), at(3.0)])
        }
    }
}
