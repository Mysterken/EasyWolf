//! What the joystick's shader is told: its shapes, and the side of the few pixels too near a
//! rim's edge for the shader to tell.

use crate::hud::{STICK_SHAPES, StickShape};
use crate::pad_images::Stick;

/// One shape of a joystick as `stick.wgsl` reads it.
#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct StickShapeUniforms {
    place: [f32; 4],
    ink: [u32; 4],
}

/// The most pixels of a joystick whose side of a rim's edge is given to the shader.
pub(super) const RIM_PIXELS: usize = 32;

/// How near a rim's inner edge, in pixels, a pixel's middle is for the shader's 32 bits not to be
/// trusted with its side.
const RIM_DOUBT: f64 = 1.0e-3;

/// The pixels of row `y` of a `width` wide square whose middles are within [`RIM_DOUBT`] of
/// `edge` pixels from `(cx, cy)`, each with whether the canvas's own `disc` takes it for rim.
fn in_doubt_on_row(
    (cx, cy): (f64, f64),
    edge: f64,
    y: u32,
    width: u32,
) -> impl Iterator<Item = (u32, bool)> {
    let dy = f64::from(y) + 0.5 - cy;
    // Squares of the nearest and farthest distances in doubt.
    let near = (edge - RIM_DOUBT).max(0.0).powi(2);
    let far = (edge + RIM_DOUBT).max(0.0).powi(2);
    let width = if dy.abs() > edge + RIM_DOUBT {
        0
    } else {
        width
    };
    // The edge crosses the row at most twice; look at the pixels around each crossing.
    let half = (edge * edge - dy * dy).max(0.0).sqrt();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let [left, right] = [cx - half, cx + half].map(|crossing| (crossing - 2.0).max(0.0) as u32);
    let first = left..(left + 4).min(width);
    let second = right.max(left + 4)..(right + 4).min(width);
    first.chain(second).filter_map(move |x| {
        let dx = f64::from(x) + 0.5 - cx;
        let squared = dx * dx + dy * dy;
        (squared > near && squared < far).then(|| (x, dx.hypot(dy) > edge))
    })
}

/// The pixels of a `size` sized square whose middles are within [`RIM_DOUBT`] of where the rim of
/// a disc of `shapes` starts: a disc takes its rim's color from there out, so a rounding the
/// other way paints a pixel in the wrong color altogether. Each is packed as `stick.wgsl` reads
/// it: x, y, the shape and whether it is rim. The count is of all of them, held or not.
pub(super) fn rim_pixels(
    shapes: &[StickShape],
    (width, height): (u32, u32),
) -> ([u32; RIM_PIXELS], usize) {
    let mut pixels = [0; RIM_PIXELS];
    let mut count = 0;
    let discs = (0_u32..)
        .zip(shapes)
        .filter(|(_, disc)| disc.border.is_some());
    for (shape, disc) in discs {
        let entries = (0..height).flat_map(|y| {
            in_doubt_on_row(disc.centre, disc.radius - 1.0, y, width)
                .map(move |(x, rim)| x | y << 13 | shape << 26 | u32::from(rim) << 29)
        });
        for entry in entries {
            if let Some(slot) = pixels.get_mut(count) {
                *slot = entry;
            }
            count += 1;
        }
    }
    (pixels, count)
}

/// What `stick.wgsl` reads: 416 bytes, all a moving knob sends to the GPU.
#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct StickUniforms {
    rect: [f32; 4],
    target_size: [f32; 2],
    opacity: f32,
    /// How many of `rim_pixels` hold a pixel.
    rim_count: u32,
    shapes: [StickShapeUniforms; STICK_SHAPES],
    rim_pixels: [u32; RIM_PIXELS],
}

impl StickUniforms {
    pub(super) fn new(stick: &Stick, screen: (u32, u32)) -> Self {
        let (rim_pixels, rim_count) =
            rim_pixels(&stick.shapes, (stick.rect.width, stick.rect.height));
        // Screen coordinates and radii are far within what an f32 tells apart to a fraction of
        // a pixel.
        #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
        let data = Self {
            rect: [
                stick.rect.x as f32,
                stick.rect.y as f32,
                stick.rect.width as f32,
                stick.rect.height as f32,
            ],
            target_size: [screen.0 as f32, screen.1 as f32],
            opacity: stick.opacity,
            #[allow(clippy::cast_possible_truncation)]
            rim_count: rim_count.min(RIM_PIXELS) as u32,
            rim_pixels,
            shapes: stick.shapes.map(|shape| {
                let border = shape.border.unwrap_or(shape.fill);
                StickShapeUniforms {
                    place: [
                        shape.centre.0 as f32,
                        shape.centre.1 as f32,
                        shape.radius as f32,
                        shape.line.unwrap_or(0.0) as f32,
                    ],
                    // The mask holds one gray: the red of each color.
                    ink: [
                        u32::from(shape.fill[0]),
                        u32::from(shape.fill[3]),
                        u32::from(border[0]),
                        u32::from(border[3]),
                    ],
                }
            }),
        };
        data
    }
}
