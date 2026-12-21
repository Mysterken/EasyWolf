//! What command 124 reads of a picture (`picture_info`) and the hit tests behind the
//! hover field: the measured size, corners and triangle test.

use super::*;

/// Pixel sizes the engine cannot work out alone: the host loads the images
/// and lays out the text.
pub trait PictureMetrics {
    /// Width and height of image file `file` (as a picture names it), or
    /// `None` when it cannot be loaded.
    fn image_size(&self, file: &str) -> Option<(u32, u32)>;
    /// Width and height of the image of a picture cut into `divisions` (columns, rows) cells,
    /// as the host lays it out for drawing: the whole image by default. A host that crops each
    /// cell (`<CUT/..>` on a divided picture) returns the grid of the cropped cells, which
    /// [`Picture::base_size`] divides back into one cell.
    fn divided_image_size(&self, file: &str, _divisions: (u32, u32)) -> Option<(u32, u32)> {
        self.image_size(file)
    }
    /// Width and height of `text` as a text picture lays it out.
    fn text_size(&self, text: &ExpandedText) -> (u32, u32);
    /// Playback `(position_ms, duration_ms)` of the video picture `id` showing
    /// `file`, or `None` when the host plays no video under that ID (the
    /// default: command 124 fields 21 and 22 then read 0).
    fn video_timing(&self, _id: i32, _file: &str) -> Option<(i32, i32)> {
        None
    }
    /// Synchronizes the host's base font size (`SYSTEM_BASE_FONT_SIZE`) before measuring text.
    fn set_base_font_size(&self, _size: u32) {}
}

/// The host's [`PictureMetrics`], if it installed one. It measures and
/// holds no game state, so any two compare equal.
#[derive(Clone, Default)]
pub struct Metrics(pub(super) Option<Rc<dyn PictureMetrics>>);

impl Metrics {
    /// Wraps `metrics` as the installed measurer.
    pub fn new(metrics: Rc<dyn PictureMetrics>) -> Self {
        Self(Some(metrics))
    }

    /// Returns the installed measurer, if the host gave one.
    pub fn get(&self) -> Option<&dyn PictureMetrics> {
        self.0.as_deref()
    }
}

impl fmt::Debug for Metrics {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.0.is_some() {
            "Metrics(installed)"
        } else {
            "Metrics(none)"
        })
    }
}

impl PartialEq for Metrics {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Metrics {}

/// Command 124 picture fields, in the editor's order ("Picture: X Position;
/// Y Position; Image Width; Image Height; Pattern; Opacity; Angle; Scale
/// (Not 100; for older versions); Mouse Pointer Hover?; Picture in Use?;
/// String Display Done?; Scale (Width); Scale (Height); ...").
pub mod picture_field {
    /// Picture X position in pixels.
    pub const X: i32 = 0;
    /// Picture Y position in pixels.
    pub const Y: i32 = 1;
    /// Image width.
    pub const WIDTH: i32 = 2;
    /// Image height.
    pub const HEIGHT: i32 = 3;
    /// Pattern (cell) shown.
    pub const PATTERN: i32 = 4;
    /// Opacity.
    pub const OPACITY: i32 = 5;
    /// Angle.
    pub const ANGLE: i32 = 6;
    /// Scale (older versions' single scale value).
    pub const SCALE: i32 = 7;
    /// Whether the mouse pointer hovers over the picture.
    pub const MOUSE_HOVER: i32 = 8;
    /// Whether the picture is in use.
    pub const IN_USE: i32 = 9;
    /// Whether the string display is done.
    pub const STRING_DONE: i32 = 10;
    /// Scale (width).
    pub const SCALE_WIDTH: i32 = 11;
    /// Scale (height).
    pub const SCALE_HEIGHT: i32 = 12;
    /// Free transform corners: top-left X, Y (13, 14), top-right (15, 16),
    /// bottom-left (17, 18), bottom-right (19, 20).
    pub const TOP_LEFT_X: i32 = 13;
    /// Free transform bottom-right corner Y.
    pub const BOTTOM_RIGHT_Y: i32 = 20;
    /// A video picture's playback position in milliseconds (0 without a
    /// playing video, see [`super::PictureMetrics::video_timing`]).
    pub const VIDEO_POSITION: i32 = 21;
    /// A video picture's length in milliseconds (0 without a playing video).
    pub const VIDEO_DURATION: i32 = 22;
    /// The drawing order, [`super::Picture::z_order`] (case 23).
    pub const Z_ORDER: i32 = 23;
    /// The anchor as `10 * column + row` ([`super::Anchor::origin_code`], case 24).
    pub const ORIGIN: i32 = 24;
    /// The cell grid's columns (case 25; 1 for a window picture).
    pub const DIVISIONS_X: i32 = 25;
    /// The cell grid's rows (case 26; 1 for a window picture).
    pub const DIVISIONS_Y: i32 = 26;
    /// The picture's red color percentage, [`super::PictureLook::color`]`[0]`
    /// (case 27, `100` unchanged).
    pub const COLOR_R: i32 = 27;
    /// The picture's green color percentage (case 28).
    pub const COLOR_G: i32 = 28;
    /// The picture's blue color percentage (case 29).
    pub const COLOR_B: i32 = 29;
    /// The blend mode's code ([`super::BlendMode::code`], case 30).
    pub const BLEND_MODE: i32 = 30;
    /// Whether the picture scrolls with the map (case 31, 0 or 1).
    pub const SCROLL_LINK: i32 = 31;
    /// The frames the picture's last transition was given ([`super::Picture::duration`], case 32).
    pub const DURATION: i32 = 32;
    /// The frames its transition has left to run (case 33, 0 when idle).
    pub const REMAINING_FRAMES: i32 = 33;
    /// The shortest delay still pending on a command for the picture (case 34, `-1` for none).
    pub const MIN_DELAY: i32 = 34;
    /// The longest delay still pending on a command for the picture (case 35, `-1` for none).
    pub const MAX_DELAY: i32 = 35;
}

/// What field `field` of command 124 reads from `picture` (`None`: no
/// picture under the ID), confirmed in Game.exe (the handler looks the picture
/// up, the picture object reads the field):
///
/// - no picture: `0` for "Picture in Use?", `-1` for every other field;
/// - X, Y, opacity, angle, scales: the current (interpolated) values; X
///   and Y of a free-transform picture are the middle of its current
///   corners (cases 0 and 1: the four truncated corners
///   summed, over 4);
/// - width and height: a window's size times its target zoom / 100,
///   truncated; for files and text the unscaled size of the loaded image
///   cell or laid-out text ([`Picture::base_size`]);
/// - "Scale (Not 100)": the width scale, or the height scale when the width
///   scale is 100;
/// - "Picture in Use?": 1;
/// - 13..=20, the free transform corners (`Picture::corner_field`): -1
///   when the picture has none (clear);
/// - "String Display Done?": -1 for file and window pictures (set only by the string picture show, is clear);
/// - 21 and 22, a video's position and length in milliseconds, as the host's
///   [`PictureMetrics::video_timing`] gives them for a file picture; 0 when it
///   plays no video under `id`;
/// - 23, the Z-order ([`Picture::z_order`]);
/// - 27..=29, the current interpolated color percentages red, green and blue
///   (`0..=200`, `100` unchanged), without the active command 290 flash /
///   color adjustment offsets.
///
/// A size the host cannot measure (no [`PictureMetrics`], or an image that
/// does not load) reads 0, and a string picture's "String Display Done?"
/// reads 1 once its typewriter has shown all the text ([`Picture::text_reveal`]), else 0:
/// none of these end the command.
///
/// - 8, "Mouse Pointer Hover?": 1 when `mouse` (system variables 71 / 72)
///   lies on the picture as drawn ([`Picture::is_under`], with the default
///   [`HoverView`]: no camera, far edges out), else 0.
/// - 0, 1 and 13..=20 of a picture linked to the scroll: the camera of the [`HoverView`] comes
///   off (none for [`picture_info`]); corners a picture has none of keep reading -1.
///
/// - 24, the anchor as `10 * column + row` ([`Anchor::origin_code`]);
/// - 25 and 26, the cell grid's columns and rows (1 for a window picture);
/// - 30 and 31, the blend mode's code and whether the picture scrolls with the map;
/// - 32 and 33, the frames the last transition was given ([`Picture::duration`], kept after it
///   ends) and the frames it has left (0 when idle);
/// - 34 and 35, the shortest and longest delay pending on a command for the picture: `-1` here,
///   as a lone picture knows nothing of the queue ([`Pictures::info`] answers them).
///
/// `None` (not answered) for fields after 35.
pub fn picture_info(
    id: i32,
    picture: Option<&Picture>,
    field: i32,
    metrics: Option<&dyn PictureMetrics>,
    mouse: (i32, i32),
) -> Option<i32> {
    picture_info_with(id, picture, field, metrics, mouse, HoverView::default())
}

/// [`picture_info`] with the camera and the edge rule field 8 hit-tests with (`view`).
// lint-complexity: allow(reason = "flat table: one arm per command 124 picture field")
pub fn picture_info_with(
    id: i32,
    picture: Option<&Picture>,
    field: i32,
    metrics: Option<&dyn PictureMetrics>,
    mouse: (i32, i32),
    view: HoverView,
) -> Option<i32> {
    use picture_field::{
        ANGLE, BLEND_MODE, BOTTOM_RIGHT_Y, COLOR_B, COLOR_G, COLOR_R, DIVISIONS_X, DIVISIONS_Y,
        DURATION, HEIGHT, IN_USE, MAX_DELAY, MIN_DELAY, MOUSE_HOVER, OPACITY, ORIGIN, PATTERN,
        REMAINING_FRAMES, SCALE, SCALE_HEIGHT, SCALE_WIDTH, SCROLL_LINK, STRING_DONE, TOP_LEFT_X,
        VIDEO_DURATION, VIDEO_POSITION, WIDTH, X, Y, Z_ORDER,
    };
    let Some(picture) = picture else {
        return Some(if field == IN_USE { 0 } else { -1 });
    };
    let look = &picture.look;
    let (x, y) = look.free_transform.map_or((look.x, look.y), corner_middle);
    let value = match field {
        X => x,
        Y => y,
        WIDTH => measured(picture, metrics).0,
        HEIGHT => measured(picture, metrics).1,
        PATTERN => picture.pattern,
        OPACITY => look.opacity,
        ANGLE => look.angle,
        SCALE if look.zoom_width != FULL_PERCENT => look.zoom_width,
        SCALE => look.zoom_height,
        IN_USE => 1,
        STRING_DONE => match picture.source {
            PictureSource::Text(_) => i32::from(picture.text_done()),
            PictureSource::File(_) | PictureSource::Window { .. } => -1,
        },
        VIDEO_POSITION | VIDEO_DURATION => {
            let timing = match (&picture.source, metrics) {
                (PictureSource::File(file), Some(metrics)) => metrics.video_timing(id, file),
                _ => None,
            };
            let (position, duration) = timing.unwrap_or((0, 0));
            if field == VIDEO_POSITION {
                position
            } else {
                duration
            }
        }
        SCALE_WIDTH => look.zoom_width,
        SCALE_HEIGHT => look.zoom_height,
        TOP_LEFT_X..=BOTTOM_RIGHT_Y => {
            #[allow(
                clippy::arithmetic_side_effects,
                reason = "the match arm keeps `field` within `TOP_LEFT_X..=BOTTOM_RIGHT_Y`, a small range"
            )]
            let corner = usize::try_from(field - TOP_LEFT_X).unwrap_or(0);
            picture.corner_field(corner)
        }
        Z_ORDER => picture.z_order,
        COLOR_R => look.color[0],
        COLOR_G => look.color[1],
        COLOR_B => look.color[2],
        MOUSE_HOVER => i32::from(picture.is_under(mouse, metrics, view)),
        ORIGIN => picture.anchor.origin_code(),
        DIVISIONS_X => {
            if matches!(picture.source, PictureSource::Window { .. }) {
                1
            } else {
                i32::try_from(picture.divisions.0).unwrap_or(1)
            }
        }
        DIVISIONS_Y => {
            if matches!(picture.source, PictureSource::Window { .. }) {
                1
            } else {
                i32::try_from(picture.divisions.1).unwrap_or(1)
            }
        }
        BLEND_MODE => picture.blend.code(),
        SCROLL_LINK => i32::from(picture.link_to_scroll),
        DURATION => i32::try_from(picture.duration).unwrap_or(i32::MAX),
        REMAINING_FRAMES => picture.motion.map_or(0, |m| {
            i32::try_from(m.duration.saturating_sub(m.elapsed)).unwrap_or(i32::MAX)
        }),
        MIN_DELAY | MAX_DELAY => -1,
        _ => return None,
    };
    // A picture linked to the scroll reads relative to the screen: the camera comes off its
    // position and, when it has them, its free transform corners (13..=20 alternate X, Y).
    // Without a free transform the corners read -1 as they are.
    let scrolled = picture.link_to_scroll;
    let corner = (TOP_LEFT_X..=BOTTOM_RIGHT_Y).contains(&field) && look.free_transform.is_some();
    let (camera_x, camera_y) = view.camera;
    Some(match field {
        X if scrolled => value.saturating_sub(camera_x),
        Y if scrolled => value.saturating_sub(camera_y),
        _ if scrolled && corner => {
            let camera = if field.saturating_sub(TOP_LEFT_X) % 2 == 0 {
                camera_x
            } else {
                camera_y
            };
            value.saturating_sub(camera)
        }
        _ => value,
    })
}

/// Whether `point` lies in the triangle `a`, `b`, `c` (edges included).
pub(super) fn in_triangle(point: (i32, i32), [a, b, c]: [(i32, i32); 3]) -> bool {
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "the products are of two `i32`s widened to `i64` (below 2^62), so their difference cannot overflow; the `i32` differences wrap explicitly"
    )]
    let side = |from: (i32, i32), to: (i32, i32)| {
        let cross = i64::from(to.0.wrapping_sub(from.0)) * i64::from(point.1.wrapping_sub(from.1))
            - i64::from(to.1.wrapping_sub(from.1)) * i64::from(point.0.wrapping_sub(from.0));
        cross.signum()
    };
    let signs = [side(a, b), side(b, c), side(c, a)];
    !(signs.contains(&1) && signs.contains(&-1))
}

/// `picture`'s width and height as command 124 reads them, `(0, 0)` when
/// they cannot be measured.
pub(super) fn measured(picture: &Picture, metrics: Option<&dyn PictureMetrics>) -> (i32, i32) {
    metrics
        .and_then(|metrics| picture.size(metrics))
        .unwrap_or((0, 0))
}

/// What a mouse hit test needs besides the picture: the map camera (for a picture linked to the
/// scroll) and the edge rule of the game's era.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HoverView {
    /// The map camera in whole pixels, subtracted from a picture linked to the scroll.
    pub camera: (i32, i32),
    /// The right and bottom edges of the box count as on the picture (`Game.dat` version below
    /// 364); otherwise they are out.
    pub inclusive_far_edges: bool,
    /// How the box of a zoomed file picture is rounded ([`Picture::zoomed_box`]).
    pub picture_box: PictureBox,
}

/// One axis of a position `p` under a zoom of `percent` about `centre`:
/// `(p - centre) * (percent - 100) / 100` is added. The fraction is rounded to the nearest
/// pixel; the draw's rounding is not confirmed.
pub(super) fn spread(p: i32, centre: i32, percent: i32) -> i32 {
    let gap = f64::from(p) - f64::from(centre);
    let add = gap * f64::from(percent.saturating_sub(FULL_PERCENT)) / f64::from(FULL_PERCENT);
    p.saturating_add(trunc_to_i32(add.round()))
}

/// One edge `value` of a zoomed picture's box on the surface: spread about the zoom effect's
/// `(centre, percent)`, moved by the effect `offset` and grown by `scale`, rounded as
/// `picture_box` games do ([`Picture::zoomed_box`]).
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::as_conversions,
    reason = "the draw works these edges in single precision and cuts them to whole pixels"
)]
fn grown_edge(
    value: f64,
    zoom: Option<(i32, i32)>,
    offset: i32,
    picture_box: PictureBox,
    scale: u32,
) -> i32 {
    if picture_box == PictureBox::FloatFloor {
        let Some((centre, percent)) = zoom else {
            return ((value + f64::from(offset)) * f64::from(scale)).floor() as i32;
        };
        let edge = i64::from(value.floor() as i32);
        let gap = edge.saturating_sub(centre.into());
        let add = gap
            .saturating_mul(i64::from(percent.saturating_sub(FULL_PERCENT)))
            .checked_div(i64::from(FULL_PERCENT))
            .unwrap_or(0);
        let grown = edge
            .saturating_add(add)
            .saturating_add(offset.into())
            .saturating_mul(scale.into());
        return grown.clamp(i32::MIN.into(), i32::MAX.into()) as i32;
    }
    let mut edge = value as f32;
    if let Some((centre, percent)) = zoom {
        let added = percent.saturating_sub(FULL_PERCENT) as f32;
        edge += (edge - centre as f32) * added / FULL_PERCENT as f32;
    }
    let moved = (f64::from(edge) + f64::from(offset)) as f32;
    (moved * scale as f32) as i32
}

impl Picture {
    /// The picture's look with its effects folded in, as the draw and the hit test use it: the
    /// auto scale added to the zoom percents, the zoom effect's percent multiplied in (the size
    /// scale times `percent / 100`; where the position moves is [`Self::to_screen`]), the
    /// relative zoom multiplied in, and the relative angle and opacity added. The draw sums in a
    /// double; where those sums are cut to whole percents is not confirmed, so they are rounded to
    /// the nearest percent here.
    pub fn effect_look(&self) -> PictureLook {
        let mut look = self.look;
        let (dx, dy) = self.effects.zoom_delta();
        if (dx, dy) != (0.0, 0.0) {
            let add = |percent: i32, delta: f64| trunc_to_i32((f64::from(percent) + delta).round());
            look.zoom_width = add(look.zoom_width, dx);
            look.zoom_height = add(look.zoom_height, dy);
        }
        if let Some(zoom) = self.effects.zoom() {
            let times = |percent: i32| percent_of(percent, zoom.percent);
            look.zoom_width = times(look.zoom_width);
            look.zoom_height = times(look.zoom_height);
        }
        // The relative effects (types 12..=14) scale and turn the picture on its own, without
        // spreading it about a screen point as type 4 does.
        let (rel_x, rel_y) = self.effects.rel_zoom();
        let scaled = |percent: i32, rel: i32| percent_of(percent, rel);
        look.zoom_width = scaled(look.zoom_width, rel_x);
        look.zoom_height = scaled(look.zoom_height, rel_y);
        look.angle = look.angle.saturating_add(self.effects.angle_delta());
        look.opacity = look.opacity.saturating_add(self.effects.opacity_delta());
        look
    }

    /// A point of the picture's coordinates (its position, a free-transform corner) on the
    /// game's screen: less the camera `scroll` when the picture is linked to the map scroll,
    /// spread from the zoom effect's centre (a point of the game's screen), and only then moved
    /// by the effect offset (shift, shake, relative position), which the zoom does not scale
    /// (`WolfPicture::Draw` adds `effects.offset()` after the spread; v3.691 only).
    pub fn to_screen(&self, (px, py): (i32, i32), scroll: (i32, i32)) -> (i32, i32) {
        let (px, py) = if self.link_to_scroll {
            (px.saturating_sub(scroll.0), py.saturating_sub(scroll.1))
        } else {
            (px, py)
        };
        let (px, py) = match self.effects.zoom() {
            Some(zoom) => (
                spread(px, zoom.centre.0, zoom.percent),
                spread(py, zoom.centre.1, zoom.percent),
            ),
            None => (px, py),
        };
        let (shift_x, shift_y) = self.effects.offset();
        (px.saturating_add(shift_x), py.saturating_add(shift_y))
    }

    /// The box of an upright file picture whose cell is `cell`, when a zoom effect or a zoom
    /// that is not a whole percent decides where its edges fall; `None` otherwise, where the
    /// whole percents of [`Self::effect_look`] place it.
    ///
    /// The box is built at the picture's own zoom (the auto scale and the relative zoom folded
    /// in without rounding), its four edges are then spread about the zoom effect's centre,
    /// moved by the effect offset and grown by `scale`. `picture_box` chooses the rounding:
    /// [`PictureBox::FloatFloor`] games round the edges down and spread them in whole pixels,
    /// later ones spread them in single precision and cut the result toward zero.
    ///
    /// Returns `[left, top, right, bottom]` on a surface `scale` times the game's screen. The
    /// edges are not sorted.
    #[must_use]
    pub fn zoomed_box(
        &self,
        cell: (u32, u32),
        picture_box: PictureBox,
        scroll: (i32, i32),
        scale: u32,
    ) -> Option<[i32; 4]> {
        let (zoom_width, zoom_height) = self.unspread_zoom();
        let zoom = self
            .effects
            .zoom()
            .filter(|zoom| zoom.percent != FULL_PERCENT);
        if zoom.is_none() && zoom_width.fract() == 0.0 && zoom_height.fract() == 0.0 {
            return None;
        }
        let scroll = if self.link_to_scroll { scroll } else { (0, 0) };
        let x = self.look.x.saturating_sub(scroll.0);
        let y = self.look.y.saturating_sub(scroll.1);
        let lengths = (
            f64::from(cell.0) * zoom_width / f64::from(FULL_PERCENT),
            f64::from(cell.1) * zoom_height / f64::from(FULL_PERCENT),
        );
        let fractions = self
            .anchor
            .fractions()
            .filter(|_| picture_box != PictureBox::IntegerOffsets);
        let (left, top, right, bottom) = if let Some((fx, fy)) = fractions {
            let left = f64::from(x) - fx * lengths.0;
            let top = f64::from(y) - fy * lengths.1;
            (left, top, left + lengths.0, top + lengths.1)
        } else {
            // The offsets come from the whole-pixel signed size, the far edges keep the whole
            // signed fraction: a mirrored picture's far edge lies before its near one.
            let half = |cells: u32, zoom: f64| {
                trunc_to_i32(f64::from(cells) * 0.5 * zoom / f64::from(FULL_PERCENT))
            };
            let full = |cells: u32, zoom: f64| {
                trunc_to_i32(f64::from(cells) * zoom / f64::from(FULL_PERCENT))
            };
            let (half_x, full_x) = match self.anchor {
                Anchor::Center | Anchor::TopCenter | Anchor::BottomCenter => {
                    (half(cell.0, zoom_width), 0)
                }
                Anchor::TopRight | Anchor::BottomRight => (0, full(cell.0, zoom_width)),
                _ => (0, 0),
            };
            let (half_y, full_y) = match self.anchor {
                Anchor::Center => (half(cell.1, zoom_height), 0),
                Anchor::BottomLeft | Anchor::BottomRight | Anchor::BottomCenter => {
                    (0, full(cell.1, zoom_height))
                }
                _ => (0, 0),
            };
            let left = f64::from(x.saturating_sub(half_x).saturating_sub(full_x));
            let top = f64::from(y.saturating_sub(half_y).saturating_sub(full_y));
            (left, top, left + lengths.0, top + lengths.1)
        };
        let offset = self.effects.offset();
        let edge = |value: f64, centre: fn((i32, i32)) -> i32| {
            let zoom = zoom.map(|zoom| (centre(zoom.centre), zoom.percent));
            grown_edge(value, zoom, centre(offset), picture_box, scale)
        };
        Some([
            edge(left, |point| point.0),
            edge(top, |point| point.1),
            edge(right, |point| point.0),
            edge(bottom, |point| point.1),
        ])
    }

    /// The zoom percentages before the zoom effect: the auto scale added and the relative zoom
    /// multiplied in, kept in full precision.
    fn unspread_zoom(&self) -> (f64, f64) {
        let (dx, dy) = self.effects.zoom_delta();
        let (rel_x, rel_y) = self.effects.rel_zoom();
        let zoom = |percent: i32, delta: f64, rel: i32| {
            (f64::from(percent) + delta) * f64::from(rel) / f64::from(FULL_PERCENT)
        };
        (
            zoom(self.look.zoom_width, dx, rel_x),
            zoom(self.look.zoom_height, dy, rel_y),
        )
    }

    /// Whether the screen point `mouse` is on the picture, in the screen coordinates it is
    /// drawn at (Game.exe's `IsMouseOver` runs the draw without painting): the effective look
    /// ([`Self::effect_look`]) placed by [`Self::to_screen`] with `view.camera`. Rotation is
    /// ignored. A free-transformed picture is the quad of its corners (edges included); any
    /// other is its anchored box, the cell scaled by the zoom, normalized when a zoom is
    /// negative, with the left and top edges in and the right and bottom edges in or out as
    /// `view.inclusive_far_edges` says. A picture the host cannot measure has no box.
    pub fn is_under(
        &self,
        mouse: (i32, i32),
        metrics: Option<&dyn PictureMetrics>,
        view: HoverView,
    ) -> bool {
        let look = self.effect_look();
        if let Some(corners) = look.free_transform {
            let [top_left, top_right, bottom_left, bottom_right] =
                corners.map(|corner| self.to_screen(corner, view.camera));
            return in_triangle(mouse, [top_left, top_right, bottom_right])
                || in_triangle(mouse, [top_left, bottom_right, bottom_left]);
        }
        let Some((first_x, first_y, second_x, second_y)) =
            self.anchored_box(&look, metrics, (view.camera, view.picture_box))
        else {
            return false;
        };
        let within = |point: i32, a: i64, b: i64| {
            let point = i64::from(point);
            let (low, high) = (a.min(b), a.max(b));
            point >= low
                && if view.inclusive_far_edges {
                    point <= high
                } else {
                    point < high
                }
        };
        within(mouse.0, first_x, second_x) && within(mouse.1, first_y, second_y)
    }

    /// The corners `(x0, y0, x1, y1)` of the picture's anchored box on the game's screen for
    /// `look`: the cell scaled by the zoom (signs kept) and placed by [`Self::to_screen`]; `None`
    /// when the host cannot measure the picture. The corners are not sorted.
    fn anchored_box(
        &self,
        look: &PictureLook,
        metrics: Option<&dyn PictureMetrics>,
        (camera, picture_box): ((i32, i32), PictureBox),
    ) -> Option<(i64, i64, i64, i64)> {
        let (width, height) = self.base_size(metrics?)?;
        if matches!(self.source, PictureSource::File(_)) {
            let cell = (width.unsigned_abs(), height.unsigned_abs());
            if let Some([left, top, right, bottom]) = self.zoomed_box(cell, picture_box, camera, 1)
            {
                return Some((left.into(), top.into(), right.into(), bottom.into()));
            }
        }
        #[allow(
            clippy::arithmetic_side_effects,
            reason = "two `i32`s widened to `i64` multiply below 2^62, and `FULL_PERCENT` is a non-zero constant"
        )]
        let scale = |size: i32, percent: i32| {
            let scaled = i64::from(size) * i64::from(percent) / i64::from(FULL_PERCENT);
            i32::try_from(scaled).unwrap_or(if scaled < 0 { i32::MIN } else { i32::MAX })
        };
        // The sizes keep the zoom's sign: the anchor's share is taken from the signed size, so a
        // negative zoom puts the box on the other side of the anchor point.
        let (width, height) = (
            scale(width, look.zoom_width),
            scale(height, look.zoom_height),
        );
        let (dx, dy) = self.anchor.top_left_offset(width, height);
        let (x, y) = self.to_screen((look.x, look.y), camera);
        let (first_x, first_y) = (
            i64::from(x).saturating_add(i64::from(dx)),
            i64::from(y).saturating_add(i64::from(dy)),
        );
        let (second_x, second_y) = (
            first_x.saturating_add(i64::from(width)),
            first_y.saturating_add(i64::from(height)),
        );
        Some((first_x, first_y, second_x, second_y))
    }

    /// Whether the picture is visible (opacity above 0) but its box lies wholly outside the
    /// `screen` (width, height): a button command 124 can read the mouse over of that nobody
    /// can see or reach. A free-transformed picture is judged by the bounding box of its corners.
    pub fn is_offscreen(
        &self,
        screen: (i32, i32),
        metrics: Option<&dyn PictureMetrics>,
        (camera, picture_box): ((i32, i32), PictureBox),
    ) -> bool {
        let look = self.effect_look();
        if look.opacity <= 0 {
            return false;
        }
        let (low_x, low_y, high_x, high_y) = if let Some(corners) = look.free_transform {
            let points = corners.map(|corner| self.to_screen(corner, camera));
            let xs = points.map(|(x, _)| i64::from(x));
            let ys = points.map(|(_, y)| i64::from(y));
            (
                xs.into_iter().min().unwrap_or(0),
                ys.into_iter().min().unwrap_or(0),
                xs.into_iter().max().unwrap_or(0),
                ys.into_iter().max().unwrap_or(0),
            )
        } else {
            let Some((x0, y0, x1, y1)) = self.anchored_box(&look, metrics, (camera, picture_box))
            else {
                return false;
            };
            (x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1))
        };
        high_x < 0 || high_y < 0 || low_x >= i64::from(screen.0) || low_y >= i64::from(screen.1)
    }

    /// The size Game.exe keeps for a file or text picture: one cell of the
    /// image (the image cut into `divisions`; Game.exe reads it from the
    /// loaded cell's handle), or the laid-out text. A window's is its own
    /// width and height. `None` when the image cannot be measured.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "the divisors are `across.max(1)` and `down.max(1)`, at least 1"
    )]
    pub fn base_size(&self, metrics: &dyn PictureMetrics) -> Option<(i32, i32)> {
        let to_i32 = |n: u32| i32::try_from(n).unwrap_or(i32::MAX);
        match &self.source {
            PictureSource::File(file) => {
                let (across, down) = self.divisions;
                let (width, height) = metrics.divided_image_size(file, self.divisions)?;
                Some((to_i32(width / across.max(1)), to_i32(height / down.max(1))))
            }
            PictureSource::Text(text) => {
                let (width, height) = metrics.text_size(text);
                Some((to_i32(width), to_i32(height)))
            }
            PictureSource::Window { width, height, .. } => Some((*width, *height)),
        }
    }

    /// Width and height as command 124 reads them: a window scaled by its
    /// target zoom (Game.exe: size × zoom / 100), other pictures
    /// unscaled.
    pub(super) fn size(&self, metrics: &dyn PictureMetrics) -> Option<(i32, i32)> {
        let (width, height) = self.base_size(metrics)?;
        if !matches!(self.source, PictureSource::Window { .. }) {
            return Some((width, height));
        }
        let target = self.target();
        #[allow(
            clippy::arithmetic_side_effects,
            reason = "two `i32`s widened to `i64` multiply below 2^62, and `FULL_PERCENT` is a non-zero constant"
        )]
        let scale = |size: i32, percent: i32| {
            let scaled = i64::from(size) * i64::from(percent) / i64::from(FULL_PERCENT);
            i32::try_from(scaled).unwrap_or(if scaled < 0 { i32::MIN } else { i32::MAX })
        };
        Some((
            scale(width, target.zoom_width),
            scale(height, target.zoom_height),
        ))
    }
}
