//! RGBA texture assets and clipped rectangle blitting.

use crate::color::Color;
use crate::error::RenderError;
use crate::framebuffer::FrameBuffer;
use crate::tone::toned;

/// A rectangle in texture pixel space.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

/// A `width` x `height` row-major RGBA image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Texture {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<Color>,
}

impl Texture {
    /// Wraps `pixels`, which must hold exactly `width * height` colors.
    pub fn from_rgba(width: u32, height: u32, pixels: Vec<Color>) -> Result<Self, RenderError> {
        let expected = (width as usize)
            .checked_mul(height as usize)
            .ok_or(RenderError::InvalidDimensions { width, height })?;
        if pixels.len() != expected {
            return Err(RenderError::InvalidDimensions { width, height });
        }
        Ok(Self {
            width,
            height,
            pixels,
        })
    }

    /// Decodes a PNG or JPEG, whichever the bytes hold; `DxLib` links both
    /// decoders.
    pub fn from_image_bytes(bytes: &[u8]) -> Result<Self, RenderError> {
        let image = image::load_from_memory(bytes)
            .map_err(|e| RenderError::ImageDecode(e.to_string()))?
            .to_rgba8();
        let (width, height) = image.dimensions();
        let pixels = image
            .pixels()
            .map(|&image::Rgba([r, g, b, a])| Color::rgba(r, g, b, a))
            .collect();
        Self::from_rgba(width, height, pixels)
    }

    pub fn from_png_bytes(bytes: &[u8]) -> Result<Self, RenderError> {
        Self::from_image_bytes(bytes)
    }

    /// The pixel at `(x, y)`, or transparent outside the texture.
    #[inline]
    pub fn get_pixel(&self, x: u32, y: u32) -> Color {
        if x < self.width && y < self.height {
            let index = y as usize * self.width as usize + x as usize;
            self.pixels
                .get(index)
                .copied()
                .unwrap_or(Color::TRANSPARENT)
        } else {
            Color::TRANSPARENT
        }
    }

    /// Alpha-blends the `src` region onto `dest` with its top-left at
    /// `(dest_x, dest_y)`. The region is clipped against the texture and all
    /// four edges of `dest`, so negative and off-screen positions are safe.
    pub fn blit_rect(&self, dest: &mut FrameBuffer, dest_x: i32, dest_y: i32, src: Rect) {
        self.blit_rect_with_opacity(dest, dest_x, dest_y, src, u8::MAX);
    }

    /// Like [`Self::blit_rect`], with every source pixel's alpha scaled by
    /// `opacity / 255` (rounded) first. Opacity 0 draws nothing.
    pub fn blit_rect_with_opacity(
        &self,
        dest: &mut FrameBuffer,
        dest_x: i32,
        dest_y: i32,
        src: Rect,
        opacity: u8,
    ) {
        self.blit_rect_toned(dest, dest_x, dest_y, src, opacity, [0; 3]);
    }

    /// Like [`Self::blit_rect_with_opacity`], each source pixel drawn with
    /// tone `offsets` first (red, green, blue, `0` unchanged; see
    /// [`crate::tone::apply_screen_tone`]).
    pub fn blit_rect_toned(
        &self,
        dest: &mut FrameBuffer,
        dest_x: i32,
        dest_y: i32,
        src: Rect,
        opacity: u8,
        offsets: [i32; 3],
    ) {
        if opacity == 0 {
            return;
        }
        let src_w = src.width.min(self.width.saturating_sub(src.x));
        let src_h = src.height.min(self.height.saturating_sub(src.y));
        let Some((skip_x, start_x, copy_w)) = clip_axis(dest_x, src_w, dest.width) else {
            return;
        };
        let Some((skip_y, start_y, copy_h)) = clip_axis(dest_y, src_h, dest.height) else {
            return;
        };

        for row in 0..copy_h {
            let (sy, dy) = (src.y + skip_y + row, start_y + row);
            for col in 0..copy_w {
                let mut color = self.get_pixel(src.x + skip_x + col, sy);
                if offsets != [0; 3] {
                    color = toned(color, offsets);
                }
                dest.blend_pixel(
                    to_i32(start_x + col),
                    to_i32(dy),
                    with_opacity(color, opacity),
                );
            }
        }
    }

    /// Draws the `src` region stretched over the destination rectangle from
    /// `(x1, y1)` to `(x2, y2)` (right and bottom edges excluded), nearest
    /// pixel, with every pixel's alpha scaled by `opacity / 255` (`DxLib`'s
    /// `DrawExtendGraph` in its default nearest mode). An empty rectangle
    /// draws nothing.
    pub fn blit_rect_stretched(
        &self,
        dest: &mut FrameBuffer,
        (x1, y1, x2, y2): (i32, i32, i32, i32),
        src: Rect,
        opacity: u8,
    ) {
        if opacity == 0 || x2 <= x1 || y2 <= y1 || src.width == 0 || src.height == 0 {
            return;
        }
        let (w, h) = (i64::from(x2) - i64::from(x1), i64::from(y2) - i64::from(y1));
        let visible_x = i64::from(x1).max(0)..i64::from(x2).min(i64::from(dest.width));
        let visible_y = i64::from(y1).max(0)..i64::from(y2).min(i64::from(dest.height));
        for dy in visible_y {
            let sy = (dy - i64::from(y1)) * i64::from(src.height) / h;
            let sy = src.y + u32::try_from(sy).unwrap_or(0);
            for dx in visible_x.clone() {
                let sx = (dx - i64::from(x1)) * i64::from(src.width) / w;
                let sx = src.x + u32::try_from(sx).unwrap_or(0);
                let color = with_opacity(self.get_pixel(sx, sy), opacity);
                dest.blend_pixel(
                    i32::try_from(dx).unwrap_or(i32::MAX),
                    i32::try_from(dy).unwrap_or(i32::MAX),
                    color,
                );
            }
        }
    }
}

/// `color` with its alpha scaled by `opacity / 255`, rounded.
#[inline]
fn with_opacity(color: Color, opacity: u8) -> Color {
    if opacity == u8::MAX {
        return color;
    }
    let alpha = (u32::from(color.a) * u32::from(opacity) + 127) / 255;
    Color {
        a: u8::try_from(alpha).unwrap_or(u8::MAX),
        ..color
    }
}

/// Clips a span of `len` pixels placed at `pos` against `0..limit`.
/// Returns `(source pixels skipped, first destination pixel, visible length)`,
/// or `None` when nothing is visible.
fn clip_axis(pos: i32, len: u32, limit: u32) -> Option<(u32, u32, u32)> {
    let (skip, start) = match u32::try_from(pos) {
        Ok(start) => (0, start),
        Err(_) => (pos.unsigned_abs(), 0),
    };
    let visible = len.checked_sub(skip)?.min(limit.checked_sub(start)?);
    (visible > 0).then_some((skip, start, visible))
}

fn to_i32(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::ImageEncoder;
    use image::codecs::jpeg::JpegEncoder;
    use image::codecs::png::PngEncoder;
    use pretty_assertions::assert_eq;

    /// A 4 x 4 texture whose pixel `(x, y)` is `rgb(x, y, 1)`.
    fn gradient() -> Texture {
        let pixels = (0..4)
            .flat_map(|y| (0..4).map(move |x| Color::rgb(x, y, 1)))
            .collect();
        Texture::from_rgba(4, 4, pixels).unwrap()
    }

    /// Pixels of `fb` that are not the black background.
    fn painted(fb: &FrameBuffer) -> Vec<(u32, u32, Color)> {
        (0..fb.height)
            .flat_map(|y| (0..fb.width).map(move |x| (x, y)))
            .filter_map(|(x, y)| fb.get_pixel(x, y).map(|c| (x, y, c)))
            .filter(|&(_, _, c)| c != Color::BLACK)
            .collect()
    }

    #[test]
    fn validates_dimensions() {
        assert!(Texture::from_rgba(2, 2, vec![Color::RED; 4]).is_ok());
        assert!(Texture::from_rgba(0, 0, Vec::new()).is_ok());
        for (w, h, len) in [(2, 2, 3), (2, 2, 5), (3, 1, 0)] {
            assert!(matches!(
                Texture::from_rgba(w, h, vec![Color::RED; len]),
                Err(RenderError::InvalidDimensions { .. })
            ));
        }
    }

    #[test]
    fn get_pixel_outside_is_transparent() {
        let t = gradient();
        assert_eq!(t.get_pixel(3, 3), Color::rgb(3, 3, 1));
        assert_eq!(t.get_pixel(4, 0), Color::TRANSPARENT);
        assert_eq!(t.get_pixel(0, 4), Color::TRANSPARENT);
    }

    #[test]
    fn blits_full_rect() {
        let mut fb = FrameBuffer::new(6, 6);
        gradient().blit_rect(&mut fb, 1, 2, Rect::new(0, 0, 4, 4));
        let px = painted(&fb);
        assert_eq!(px.len(), 16);
        assert_eq!(px[0], (1, 2, Color::rgb(0, 0, 1)));
        assert_eq!(px[15], (4, 5, Color::rgb(3, 3, 1)));
    }

    #[test]
    fn blits_partial_rect() {
        let mut fb = FrameBuffer::new(6, 6);
        gradient().blit_rect(&mut fb, 0, 0, Rect::new(2, 1, 2, 3));
        let px = painted(&fb);
        assert_eq!(px.len(), 6);
        assert_eq!(px[0], (0, 0, Color::rgb(2, 1, 1)));
        assert_eq!(px[5], (1, 2, Color::rgb(3, 3, 1)));
    }

    #[test]
    fn clips_source_rect_to_texture() {
        let mut fb = FrameBuffer::new(6, 6);
        gradient().blit_rect(&mut fb, 0, 0, Rect::new(3, 3, 10, 10));
        assert_eq!(painted(&fb), vec![(0, 0, Color::rgb(3, 3, 1))]);
        let mut fb = FrameBuffer::new(6, 6);
        gradient().blit_rect(&mut fb, 0, 0, Rect::new(u32::MAX, 0, u32::MAX, 4));
        assert!(painted(&fb).is_empty());
    }

    #[test]
    fn clips_negative_destination() {
        let mut fb = FrameBuffer::new(6, 6);
        gradient().blit_rect(&mut fb, -3, -2, Rect::new(0, 0, 4, 4));
        // Only source columns 3 and rows 2..4 land on screen.
        assert_eq!(
            painted(&fb),
            vec![(0, 0, Color::rgb(3, 2, 1)), (0, 1, Color::rgb(3, 3, 1))]
        );
    }

    #[test]
    fn clips_beyond_screen_edges() {
        let mut fb = FrameBuffer::new(6, 6);
        gradient().blit_rect(&mut fb, 4, 5, Rect::new(0, 0, 4, 4));
        assert_eq!(
            painted(&fb),
            vec![(4, 5, Color::rgb(0, 0, 1)), (5, 5, Color::rgb(1, 0, 1))]
        );
    }

    #[test]
    fn fully_off_screen_blits_nothing() {
        let t = gradient();
        let positions = [
            (-4, 0),
            (0, -4),
            (6, 0),
            (0, 6),
            (i32::MIN, i32::MIN),
            (i32::MAX, i32::MAX),
        ];
        for (x, y) in positions {
            let mut fb = FrameBuffer::new(6, 6);
            t.blit_rect(&mut fb, x, y, Rect::new(0, 0, 4, 4));
            assert!(painted(&fb).is_empty(), "blit at ({x}, {y})");
        }
        let mut fb = FrameBuffer::new(6, 6);
        t.blit_rect(&mut fb, 0, 0, Rect::new(0, 0, 0, 4));
        assert!(painted(&fb).is_empty());
    }

    #[test]
    fn blit_alpha_blends() {
        let half_white = Texture::from_rgba(1, 1, vec![Color::rgba(255, 255, 255, 128)]).unwrap();
        let mut fb = FrameBuffer::new(1, 1);
        half_white.blit_rect(&mut fb, 0, 0, Rect::new(0, 0, 1, 1));
        assert_eq!(fb.get_pixel(0, 0), Some(Color::rgb(128, 128, 128)));
    }

    #[test]
    fn opacity_scales_source_alpha() {
        let red = Texture::from_rgba(1, 1, vec![Color::RED]).unwrap();
        let rect = Rect::new(0, 0, 1, 1);
        let mut fb = FrameBuffer::new(1, 1);
        red.blit_rect_with_opacity(&mut fb, 0, 0, rect, 128);
        assert_eq!(fb.get_pixel(0, 0), Some(Color::rgb(128, 0, 0)));
        // Opacity multiplies the texture's own alpha: 50% of 50% is 25%.
        let half_red = Texture::from_rgba(1, 1, vec![Color::rgba(255, 0, 0, 128)]).unwrap();
        let mut fb = FrameBuffer::new(1, 1);
        fb.clear(Color::BLUE);
        half_red.blit_rect_with_opacity(&mut fb, 0, 0, rect, 128);
        assert_eq!(fb.get_pixel(0, 0), Some(Color::rgb(64, 0, 191)));
        // 0 draws nothing; 255 is a plain blit.
        let mut fb = FrameBuffer::new(1, 1);
        red.blit_rect_with_opacity(&mut fb, 0, 0, rect, 0);
        assert_eq!(fb.get_pixel(0, 0), Some(Color::BLACK));
        red.blit_rect_with_opacity(&mut fb, 0, 0, rect, 255);
        assert_eq!(fb.get_pixel(0, 0), Some(Color::RED));
    }

    #[test]
    fn png_round_trip() {
        let (width, height) = (3, 2);
        let rgba: Vec<u8> = vec![
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, //
            10, 20, 30, 0, 40, 50, 60, 128, 255, 255, 255, 255,
        ];
        let mut png = Vec::new();
        PngEncoder::new(&mut png)
            .write_image(&rgba, width, height, image::ExtendedColorType::Rgba8)
            .unwrap();

        let texture = Texture::from_png_bytes(&png).unwrap();
        assert_eq!((texture.width, texture.height), (width, height));
        let decoded: Vec<u8> = texture
            .pixels
            .iter()
            .flat_map(|c| [c.r, c.g, c.b, c.a])
            .collect();
        assert_eq!(decoded, rgba);
    }

    #[test]
    fn jpeg_decodes_through_the_same_loader() {
        // A flat colour survives JPEG's lossy coding to within a few levels;
        // the format is sniffed from the bytes, not the file name.
        let (width, height) = (16, 8);
        let rgb: Vec<u8> = [200, 40, 40].repeat((width * height) as usize);
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg, 100)
            .write_image(&rgb, width, height, image::ExtendedColorType::Rgb8)
            .unwrap();

        let texture = Texture::from_image_bytes(&jpeg).unwrap();
        assert_eq!((texture.width, texture.height), (width, height));
        for c in &texture.pixels {
            assert!(c.r.abs_diff(200) <= 4 && c.g.abs_diff(40) <= 4 && c.b.abs_diff(40) <= 4);
            assert_eq!(c.a, 255);
        }
    }

    #[test]
    fn rejects_invalid_png() {
        assert!(matches!(
            Texture::from_image_bytes(b"not a png"),
            Err(RenderError::ImageDecode(_))
        ));
    }
}
