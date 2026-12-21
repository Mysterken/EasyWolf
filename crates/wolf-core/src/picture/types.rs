//! The value types of a picture's look: its source, anchor, blend mode and corners.

use super::*;

/// Where a picture's image comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PictureSource {
    /// An image file under `Data`, such as `Picture/FaceGraphic_Edy.png`.
    File(String),
    /// Text, drawn in the game font.
    Text(ExpandedText),
    /// A window of `width` x `height` pixels stretched from a 3 x 3 base
    /// image (`SystemFile/WindowBase.png`).
    Window {
        /// The image file the window's base is stretched from.
        file: String,
        /// Window width in pixels.
        width: i32,
        /// Window height in pixels.
        height: i32,
    },
}

impl PictureSource {
    /// The image file to load, if any.
    pub fn file(&self) -> Option<&str> {
        match self {
            Self::File(file) | Self::Window { file, .. } => Some(file),
            Self::Text(_) => None,
        }
    }
}

/// Which point of a picture sits at its position (header bits 12..16).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Anchor {
    /// The picture's top-left corner sits at its position.
    #[default]
    TopLeft,
    /// The picture's center sits at its position.
    Center,
    /// The picture's bottom-left corner sits at its position.
    BottomLeft,
    /// The picture's top-right corner sits at its position.
    TopRight,
    /// The picture's bottom-right corner sits at its position.
    BottomRight,
    /// The middle of the picture's top edge sits at its position.
    TopCenter,
    /// The middle of the picture's bottom edge sits at its position.
    BottomCenter,
}

impl Anchor {
    /// Returns the anchor the header's code names (0 to 6), or `None` for another code.
    pub fn from_code(code: i32) -> Option<Self> {
        Some(match code {
            0 => Self::TopLeft,
            1 => Self::Center,
            2 => Self::BottomLeft,
            3 => Self::TopRight,
            4 => Self::BottomRight,
            5 => Self::TopCenter,
            6 => Self::BottomCenter,
            _ => return None,
        })
    }

    /// The code command 124's "Origin" field (24) reads: `10 * column + row`, with the column
    /// (0 left, 1 center, 2 right) and the row (0 top, 1 center, 2 bottom) of the anchor point.
    pub fn origin_code(self) -> i32 {
        match self {
            Self::TopLeft => 0,
            Self::Center => 11,
            Self::BottomLeft => 2,
            Self::TopRight => 20,
            Self::BottomRight => 22,
            Self::TopCenter => 10,
            Self::BottomCenter => 12,
        }
    }

    /// Offset from the anchor point to the top-left corner of a `width` x
    /// `height` box.
    pub fn top_left_offset(self, width: i32, height: i32) -> (i32, i32) {
        let x = match self {
            Self::TopLeft | Self::BottomLeft => 0,
            Self::Center | Self::TopCenter | Self::BottomCenter => (width / 2).wrapping_neg(),
            Self::TopRight | Self::BottomRight => width.wrapping_neg(),
        };
        let y = match self {
            Self::TopLeft | Self::TopRight | Self::TopCenter => 0,
            Self::Center => (height / 2).wrapping_neg(),
            Self::BottomLeft | Self::BottomRight | Self::BottomCenter => height.wrapping_neg(),
        };
        (x, y)
    }

    /// [`Self::top_left_offset`] for a box that a negative zoom mirrors on the `flip` axes.
    ///
    /// Game.exe places the box with the zoom's sign: the anchor's share of the size is taken from
    /// the signed size, so the mirrored image stands on the other side of the anchor point (a
    /// bottom-right picture at `x` with zoom -100 % fills `x..x + width`, not `x - width..x`).
    pub fn mirrored_top_left_offset(
        self,
        width: i32,
        height: i32,
        flip: (bool, bool),
    ) -> (i32, i32) {
        let (x, y) = self.top_left_offset(width, height);
        (
            if flip.0 {
                width.wrapping_neg().wrapping_sub(x)
            } else {
                x
            },
            if flip.1 {
                height.wrapping_neg().wrapping_sub(y)
            } else {
                y
            },
        )
    }

    /// Where this anchor's point lies in a file picture's box, as fractions of its width and
    /// height; `None` for the edge-middle anchors, which are placed by whole halves of the zoomed
    /// size.
    #[must_use]
    pub fn fractions(self) -> Option<(f64, f64)> {
        match self {
            Anchor::TopLeft => Some((0.0, 0.0)),
            Anchor::Center => Some((0.5, 0.5)),
            Anchor::BottomLeft => Some((0.0, 1.0)),
            Anchor::TopRight => Some((1.0, 0.0)),
            Anchor::BottomRight => Some((1.0, 1.0)),
            Anchor::TopCenter | Anchor::BottomCenter => None,
        }
    }
}

/// How a picture is composited (header bits 8..12; `0xF` keeps the current
/// mode).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BlendMode {
    /// Plain alpha blending.
    #[default]
    Normal,
    /// Additive blending.
    Add,
    /// Subtractive blending.
    Subtract,
    /// Multiplicative blending.
    Multiply,
}

impl BlendMode {
    /// Returns the blend mode the header's code names (0 to 3), or `None` for another code.
    pub fn from_code(code: i32) -> Option<Self> {
        Some(match code {
            0 => Self::Normal,
            1 => Self::Add,
            2 => Self::Subtract,
            3 => Self::Multiply,
            _ => return None,
        })
    }

    /// The code command 124's "Blend Mode" field (30) reads, the inverse of [`Self::from_code`].
    pub fn code(self) -> i32 {
        match self {
            Self::Normal => 0,
            Self::Add => 1,
            Self::Subtract => 2,
            Self::Multiply => 3,
        }
    }
}

/// A free-transform picture's corners in Game.exe's slot order (
/// X, Y): top-left, top-right, bottom-left, bottom-right.
pub type Corners = [(i32, i32); 4];

/// The interpolated part of a picture's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PictureLook {
    /// Horizontal position in pixels.
    pub x: i32,
    /// Vertical position in pixels.
    pub y: i32,
    /// 0 (invisible) to 255.
    pub opacity: i32,
    /// Percent.
    pub zoom_width: i32,
    /// Vertical zoom in percent.
    pub zoom_height: i32,
    /// Tenths of a degree, clockwise (drawn on file pictures).
    pub angle: i32,
    /// Red, green, blue percentages (100 unchanged).
    pub color: [i32; 3],
    /// The four corners the image is stretched to (command 150 header bit
    /// 26; file pictures only), in place of the position, zoom and angle.
    pub free_transform: Option<Corners>,
}

impl Default for PictureLook {
    fn default() -> Self {
        Self {
            x: 0,
            y: 0,
            opacity: 255,
            zoom_width: FULL_PERCENT,
            zoom_height: FULL_PERCENT,
            angle: 0,
            color: [FULL_PERCENT; 3],
            free_transform: None,
        }
    }
}

impl PictureLook {
    /// `self` moved `elapsed / duration` of the way to `to`, each value
    /// linearly, as Game.exe works it out:
    /// `to + (self - to) * remaining / duration`, truncated, so an integer
    /// rounds toward `to`. The zoom is that formula in floating point (Game.exe
    /// keeps it as `f64`), then truncated toward zero. Corners are
    /// [`corners_toward`]'s.
    pub(super) fn toward(&self, to: &Self, elapsed: u32, duration: u32) -> Self {
        let lerp = |a: i32, b: i32| int_toward(a, b, elapsed, duration);
        let zoom = |a: i32, b: i32| {
            let duration = duration.max(1);
            let remaining = f64::from(duration.saturating_sub(elapsed));
            let (from, to) = (f64::from(a), f64::from(b));
            trunc_to_i32(to + (from - to) * remaining / f64::from(duration))
        };
        let ([r, g, b], [to_r, to_g, to_b]) = (self.color, to.color);
        Self {
            x: lerp(self.x, to.x),
            y: lerp(self.y, to.y),
            opacity: lerp(self.opacity, to.opacity),
            zoom_width: zoom(self.zoom_width, to.zoom_width),
            zoom_height: zoom(self.zoom_height, to.zoom_height),
            angle: lerp(self.angle, to.angle),
            color: [lerp(r, to_r), lerp(g, to_g), lerp(b, to_b)],
            free_transform: match (self.free_transform, to.free_transform) {
                (Some(from), Some(dest)) => Some(corners_toward(from, dest, elapsed, duration)),
                (_, dest) => dest,
            },
        }
    }
}

/// The integer `elapsed / duration` of the way from `from` to `dest`:
/// `dest + (from - dest) * remaining / duration`, the quotient truncated
/// toward zero, so rounding goes toward `dest`.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "`duration` and `elapsed` are widened `u32`s, the divisor is at least 1, and `remaining <= duration` keeps the step within the `i32` difference; the product wraps explicitly"
)]
fn int_toward(from: i32, dest: i32, elapsed: u32, duration: u32) -> i32 {
    let duration = i64::from(duration.max(1));
    let remaining = (duration - i64::from(elapsed)).max(0);
    let step = (i64::from(from) - i64::from(dest)).wrapping_mul(remaining) / duration;
    i32::try_from(i64::from(dest) + step).unwrap_or(dest)
}

/// Corners `elapsed / duration` of the way from `from` to `dest`, as the
/// draw and the moves work them out ([`int_toward`]).
pub(super) fn corners_toward(from: Corners, dest: Corners, elapsed: u32, duration: u32) -> Corners {
    let lerp = |a: i32, b: i32| int_toward(a, b, elapsed, duration);
    map_corners(from, dest, |from, dest| {
        (lerp(from.0, dest.0), lerp(from.1, dest.1))
    })
}

/// The corners `f(a, b)` of each slot of `a` and `b`.
pub(super) fn map_corners(
    a: Corners,
    b: Corners,
    f: impl Fn((i32, i32), (i32, i32)) -> (i32, i32),
) -> Corners {
    let mut out = [(0, 0); 4];
    for ((slot, a), b) in out.iter_mut().zip(a).zip(b) {
        *slot = f(a, b);
    }
    out
}

/// `corners` moved by `(dx, dy)`, saturating.
pub fn offset_corners(corners: Corners, (dx, dy): (i32, i32)) -> Corners {
    corners.map(|(x, y)| (x.saturating_add(dx), y.saturating_add(dy)))
}
